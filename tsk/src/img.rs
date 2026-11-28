//! Disk images.

use std::alloc::{Layout, alloc_zeroed, handle_alloc_error};
use std::ffi::{c_char, c_int, c_void};
use std::io::{self, Read, Seek, SeekFrom};
use std::marker::PhantomData;
use std::ops::Deref;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::Mutex;

use tsk_sys as sys;

use crate::error::{self, Error, Result};
use crate::util::{c_str, type_id, wide_path, wide_to_string};

type_id! {
    /// Image format (`TSK_IMG_TYPE_ENUM`).
    ImageType: sys::TSK_IMG_TYPE_ENUM {
        DETECT = sys::TSK_IMG_TYPE_DETECT;
        RAW = sys::TSK_IMG_TYPE_RAW;
        AFF_AFF = sys::TSK_IMG_TYPE_AFF_AFF;
        AFF_AFD = sys::TSK_IMG_TYPE_AFF_AFD;
        AFF_AFM = sys::TSK_IMG_TYPE_AFF_AFM;
        AFF_ANY = sys::TSK_IMG_TYPE_AFF_ANY;
        EWF = sys::TSK_IMG_TYPE_EWF_EWF;
        VMDK = sys::TSK_IMG_TYPE_VMDK_VMDK;
        VHD = sys::TSK_IMG_TYPE_VHD_VHD;
        EXTERNAL = sys::TSK_IMG_TYPE_EXTERNAL;
        POOL = sys::TSK_IMG_TYPE_POOL;
        LOGICAL = sys::TSK_IMG_TYPE_LOGICAL;
        UNSUPPORTED = sys::TSK_IMG_TYPE_UNSUPP;
    }
}

impl ImageType {
    /// Short name such as "raw" or "ewf".
    pub fn name(self) -> String {
        // SAFETY: returns a static string or NULL
        unsafe { c_str(sys::tsk_img_type_toname(self.0)) }.into_owned()
    }

    pub fn description(self) -> String {
        // SAFETY: returns a static string or NULL
        unsafe { c_str(sys::tsk_img_type_todesc(self.0)) }.into_owned()
    }

    /// Parses a name as accepted by the TSK tools (`-i`), e.g. "ewf".
    pub fn from_name(name: &str) -> Option<Self> {
        let name = crate::util::c_string(name).ok()?;
        // SAFETY: valid C string
        let id = unsafe { sys::tsk_img_type_toid_utf8(name.as_ptr()) };
        (id != sys::TSK_IMG_TYPE_UNSUPP).then_some(Self(id))
    }

    /// Bit mask of the image types this build of libtsk supports.
    pub fn supported() -> Self {
        // SAFETY: no arguments
        Self(unsafe { sys::tsk_img_type_supported() })
    }
}

impl std::fmt::Debug for ImageType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ImageType({})", self.name())
    }
}

/// Result of [`Image::verify`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyResult {
    /// The image format has no stored hash to verify against
    Unsupported,
    Pass,
    Fail,
}

/// Source of image data implemented in Rust, see [`Image::from_source`].
///
/// TSK serializes all calls (they happen under the image's cache lock).
pub trait ImageSource: Send + 'static {
    /// Reads up to `buf.len()` bytes at `offset`. Reading past the end
    /// returns fewer bytes.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
}

/// [`ImageSource`] over any `Read + Seek`, e.g. a `File` or a decoder of a
/// container format TSK does not support.
pub struct ReadSeekSource<R>(pub R);

impl<R: Read + Seek + Send + 'static> ImageSource for ReadSeekSource<R> {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.0.seek(SeekFrom::Start(offset))?;
        let mut total = 0;
        while total < buf.len() {
            match self.0.read(&mut buf[total..]) {
                Ok(0) => break,
                Ok(n) => total += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(total)
    }
}

/// An open disk image.
pub struct Image {
    ptr: NonNull<sys::TSK_IMG_INFO>,
}

// SAFETY: reads go through tsk_img_read, which holds the image's cache lock;
// the remaining fields are not modified after opening
unsafe impl Send for Image {}
unsafe impl Sync for Image {}

impl Image {
    /// Opens an image, detecting its format. For split images or E01 files
    /// the first segment is enough; TSK finds the others.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_segments(&[path], ImageType::DETECT, 0)
    }

    /// Opens an image from explicitly given segments.
    ///
    /// `sector_size` 0 means the default (512).
    pub fn open_segments<P: AsRef<Path>>(paths: &[P], image_type: ImageType, sector_size: u32) -> Result<Self> {
        if paths.is_empty() {
            return Err(Error::invalid_input("no image path given"));
        }
        let wide: Vec<Vec<u16>> = paths.iter().map(|p| wide_path(p.as_ref())).collect::<Result<_>>()?;
        let ptrs: Vec<*const u16> = wide.iter().map(|w| w.as_ptr()).collect();
        error::reset();
        // SAFETY: the paths are NUL-terminated and outlive the call
        let ptr = unsafe { sys::tsk_img_open(ptrs.len() as c_int, ptrs.as_ptr(), image_type.0, sector_size) };
        Ok(Image { ptr: error::check_ptr(ptr)? })
    }

    /// Opens an image whose data comes from a Rust [`ImageSource`].
    pub fn from_source<S: ImageSource>(source: S, size: u64, sector_size: u32) -> Result<Self> {
        let size = i64::try_from(size).map_err(|_| Error::invalid_input("image size too large"))?;
        // TSK_IMG_INFO embeds a 2 MB cache, so allocate it zeroed on the heap
        let layout = Layout::new::<ExternalImage>();
        // SAFETY: the layout is not zero-sized
        let ext = unsafe { alloc_zeroed(layout) } as *mut ExternalImage;
        if ext.is_null() {
            handle_alloc_error(layout);
        }
        // SAFETY: zeroed memory is valid for TSK_IMG_INFO (plain C data);
        // the source field is initialized here without reading the zeroes
        unsafe { std::ptr::addr_of_mut!((*ext).source).write(Mutex::new(Box::new(source))) };

        error::reset();
        // SAFETY: ext starts with a TSK_IMG_INFO as TSK requires; on success
        // ownership passes to TSK, which calls external_close on tsk_img_close
        let ptr = unsafe {
            sys::tsk_img_open_external(
                ext as *mut c_void,
                size,
                sector_size,
                Some(external_read),
                Some(external_close),
                Some(external_imgstat),
            )
        };
        match NonNull::new(ptr) {
            Some(ptr) => Ok(Image { ptr }),
            None => {
                let error = Error::last();
                // SAFETY: TSK did not take ownership
                unsafe { external_free(ext) };
                Err(error)
            }
        }
    }

    /// Opens a `Read + Seek` (e.g. a file or a decompressing reader) as image.
    pub fn from_reader<R: Read + Seek + Send + 'static>(mut reader: R, sector_size: u32) -> Result<Self> {
        let size = reader.seek(SeekFrom::End(0)).map_err(Error::io)?;
        Self::from_source(ReadSeekSource(reader), size, sector_size)
    }

    /// Wraps an image pointer owned by the caller.
    ///
    /// # Safety
    /// `ptr` must be an open image that is closed only by the returned value.
    pub(crate) unsafe fn from_raw(ptr: NonNull<sys::TSK_IMG_INFO>) -> Self {
        Image { ptr }
    }

    pub fn as_ptr(&self) -> *mut sys::TSK_IMG_INFO {
        self.ptr.as_ptr()
    }

    fn info(&self) -> &sys::TSK_IMG_INFO {
        // SAFETY: valid while self is alive
        unsafe { self.ptr.as_ref() }
    }

    /// Size of the image data in bytes.
    pub fn size(&self) -> u64 {
        self.info().size as u64
    }

    pub fn sector_size(&self) -> u32 {
        self.info().sector_size
    }

    pub fn image_type(&self) -> ImageType {
        ImageType(self.info().itype)
    }

    /// Paths of the image segments (empty for images from a Rust source).
    pub fn segments(&self) -> Vec<PathBuf> {
        let info = self.info();
        if info.images.is_null() {
            return Vec::new();
        }
        (0..info.num_img.max(0) as usize)
            // SAFETY: images has num_img NUL-terminated UTF-16 strings
            .map(|i| PathBuf::from(unsafe { wide_to_string(*info.images.add(i)) }))
            .collect()
    }

    /// Reads at a byte offset; returns the number of bytes read, which is
    /// less than `buf.len()` at the end of the image.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() || offset >= self.size() {
            return Ok(0);
        }
        error::reset();
        // SAFETY: buf is valid for buf.len() bytes
        let ret = unsafe { sys::tsk_img_read(self.as_ptr(), offset as i64, buf.as_mut_ptr() as *mut c_char, buf.len()) };
        error::check_len(ret)
    }

    /// Reads exactly `buf.len()` bytes at a byte offset.
    pub fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let n = self.read_at(offset, buf)?;
        if n < buf.len() {
            return Err(Error::io(io::Error::new(io::ErrorKind::UnexpectedEof, "read past the end of the image")));
        }
        Ok(())
    }

    /// Verifies the image against its stored hash (E01). `progress` gets the
    /// percentage done and a status message.
    pub fn verify<F: FnMut(i32, &str)>(&self, progress: F) -> Result<VerifyResult> {
        unsafe extern "C" fn trampoline<F: FnMut(i32, &str)>(percent: c_int, msg: *const c_char, ctx: *mut c_void) {
            // SAFETY: ctx is the closure passed below
            let f = unsafe { &mut *(ctx as *mut F) };
            let msg = unsafe { c_str(msg) };
            // A panic must not unwind into C; ignore it like a missed update
            let _ = catch_unwind(AssertUnwindSafe(|| f(percent, &msg)));
        }
        let mut progress = progress;
        error::reset();
        // SAFETY: the closure outlives the call
        let ret = unsafe {
            sys::tsk_img_verify(self.as_ptr(), Some(trampoline::<F>), &mut progress as *mut _ as *mut c_void)
        };
        match ret {
            sys::TSK_IMG_VERIFY_PASS => Ok(VerifyResult::Pass),
            sys::TSK_IMG_VERIFY_FAIL => Ok(VerifyResult::Fail),
            sys::TSK_IMG_VERIFY_UNSUPPORTED => Ok(VerifyResult::Unsupported),
            _ => Err(Error::last()),
        }
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: the image is open and owned by self
        unsafe { sys::tsk_img_close(self.as_ptr()) };
    }
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image")
            .field("type", &self.image_type())
            .field("size", &self.size())
            .field("sector_size", &self.sector_size())
            .finish()
    }
}

/// An image that borrows another TSK object, e.g. the image of a pool volume.
pub struct BorrowedImage<'a> {
    image: Image,
    _owner: PhantomData<&'a ()>,
}

impl BorrowedImage<'_> {
    /// # Safety
    /// See [`Image::from_raw`]; the image must not outlive `'a`.
    pub(crate) unsafe fn from_raw(ptr: NonNull<sys::TSK_IMG_INFO>) -> Self {
        BorrowedImage { image: unsafe { Image::from_raw(ptr) }, _owner: PhantomData }
    }

    /// The image without the lifetime; the caller must keep the owner alive.
    pub(crate) fn into_inner(self) -> Image {
        self.image
    }
}

impl Deref for BorrowedImage<'_> {
    type Target = Image;
    fn deref(&self) -> &Image {
        &self.image
    }
}

#[repr(C)]
struct ExternalImage {
    // Must be the first field: TSK casts the pointer to TSK_IMG_INFO
    info: sys::TSK_IMG_INFO,
    source: Mutex<Box<dyn ImageSource>>,
}

/// # Safety
/// `ext` must have been allocated by [`Image::from_source`].
unsafe fn external_free(ext: *mut ExternalImage) {
    unsafe {
        std::ptr::drop_in_place(std::ptr::addr_of_mut!((*ext).source));
        std::alloc::dealloc(ext as *mut u8, Layout::new::<ExternalImage>());
    }
}

unsafe extern "C" fn external_read(img: *mut sys::TSK_IMG_INFO, off: i64, buf: *mut c_char, len: usize) -> isize {
    // SAFETY: TSK passes the pointer returned by tsk_img_open_external
    let ext = unsafe { &*(img as *const ExternalImage) };
    let buf = unsafe { std::slice::from_raw_parts_mut(buf as *mut u8, len) };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut source = ext.source.lock().unwrap_or_else(|e| e.into_inner());
        source.read_at(off as u64, buf)
    }));
    match result {
        Ok(Ok(n)) => n as isize,
        Ok(Err(e)) => {
            set_read_error(&format!("external image read at {off}: {e}"));
            -1
        }
        Err(_) => {
            set_read_error(&format!("external image read at {off}: panic in ImageSource"));
            -1
        }
    }
}

fn set_read_error(message: &str) {
    let message = crate::util::c_string(&message.replace('%', "%%")).unwrap_or_default();
    // SAFETY: the format string has no conversions left
    unsafe {
        sys::tsk_error_reset();
        sys::tsk_error_set_errno(sys::TSK_ERR_IMG_READ);
        sys::tsk_error_set_errstr(message.as_ptr());
    }
}

unsafe extern "C" fn external_close(img: *mut sys::TSK_IMG_INFO) {
    // SAFETY: called once by tsk_img_close with our allocation
    unsafe { external_free(img as *mut ExternalImage) };
}

unsafe extern "C" fn external_imgstat(_img: *mut sys::TSK_IMG_INFO, _file: *mut sys::FILE) {}

//! Raw FFI bindings to libtsk (The Sleuth Kit).
//!
//! The library is linked statically from the `sleuthkit-libtsk` NuGet package
//! (see the build script); the DLLs it depends on (libewf, zlib, bzip2,
//! libvhdi, libvmdk, libcrypto) are copied next to the build outputs and their
//! directory is exported to dependent build scripts as `DEP_TSK_BIN`.
//!
//! Strings passed as `TSK_TCHAR` are UTF-16 (`u16`) on Windows. Enums are
//! generated as plain constants, so values unknown to these bindings are safe
//! to receive from the library.

#![allow(non_upper_case_globals, non_camel_case_types, non_snake_case, clippy::all)]
#![allow(rustdoc::broken_intra_doc_links, rustdoc::invalid_html_tags, rustdoc::bare_urls)]

#[cfg(feature = "bindgen")]
include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

#[cfg(not(feature = "bindgen"))]
include!("bindings.rs");

/// Version of the sleuthkit-libtsk package linked, e.g. "4.15.0.3": the libtsk
/// version and the revision of the fork's changes.
pub const PACKAGE_VERSION: &str = env!("TSK_PACKAGE_VERSION");

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn version() {
        let version = unsafe { CStr::from_ptr(tsk_version_get_str()) };
        assert_eq!(version.to_str().unwrap(), "4.15.0");
    }
}

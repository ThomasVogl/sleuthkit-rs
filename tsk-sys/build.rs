//! Locates the sleuthkit-libtsk NuGet package, extracts it into OUT_DIR and
//! emits the link directives for libtsk and the libraries it was built with.
//!
//! Package lookup:
//! - `TSK_NUGET_PACKAGE`: path of a sleuthkit-libtsk .nupkg, or
//! - `TSK_NUGET_FEED`: directory containing sleuthkit-libtsk.*.nupkg (the
//!   highest version wins), default `../../sleuthkit/win32/nuget-local`
//!   relative to this crate.
//!
//! With the `bindgen` feature the bindings are generated from the package
//! headers; set `TSK_SYS_UPDATE_BINDINGS=1` to also write them to
//! src/bindings.rs.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const PACKAGE_ID: &str = "sleuthkit-libtsk";

/// Oldest package with the changes these bindings rely on: the functions they
/// declare, and FAT, exFAT and ISO 9660 times that do not depend on the time
/// zone of the computer running the analysis.
const MIN_PACKAGE_VERSION: [u64; 4] = [4, 15, 0, 3];

fn main() {
    println!("cargo:rerun-if-env-changed=TSK_NUGET_PACKAGE");
    println!("cargo:rerun-if-env-changed=TSK_NUGET_FEED");
    println!("cargo:rerun-if-env-changed=TSK_SYS_UPDATE_BINDINGS");
    println!("cargo:rerun-if-changed=wrapper.h");

    let target = env::var("TARGET").unwrap();
    if target != "x86_64-pc-windows-msvc" {
        panic!("tsk-sys: the sleuthkit-libtsk package only supports x86_64-pc-windows-msvc, not {target}");
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    let nupkg = find_package(&manifest_dir);
    println!("cargo:rerun-if-changed={}", nupkg.display());

    let package_dir = out_dir.join("libtsk");
    extract_package(&nupkg, &package_dir).unwrap_or_else(|e| panic!("tsk-sys: cannot extract {}: {e}", nupkg.display()));

    let native_dir = package_dir.join("build").join("native");
    let manifest = read_manifest(&native_dir.join("manifest.json"));
    let include_dir = native_dir.join("include");
    let lib_dir = native_dir.join("lib").join("x64");
    let bin_dir = native_dir.join("bin").join("x64");

    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    for lib in string_list(&manifest, "static_libs") {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    for lib in string_list(&manifest, "import_libs") {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
    // Windows libraries used by libtsk (and the mbedtls merged into it)
    for lib in ["advapi32", "bcrypt", "kernel32", "ole32", "shell32", "user32"] {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }

    // Available to dependent build scripts as DEP_TSK_*
    println!("cargo:include={}", include_dir.display());
    println!("cargo:bin={}", bin_dir.display());
    let version = manifest["version"].as_str().unwrap_or_default();
    let parsed: Vec<u64> = version.split('.').map(|part| part.parse().unwrap_or(0)).collect();
    if parsed.as_slice() < MIN_PACKAGE_VERSION.as_slice() {
        panic!(
            "tsk-sys: {} has version {version}, at least {} is needed; build a newer package with              sleuthkit/win32/libtsk-nuget/build-libtsk-nuget.ps1",
            nupkg.display(),
            MIN_PACKAGE_VERSION.map(|n| n.to_string()).join(".")
        );
    }
    println!("cargo:version={version}");
    println!("cargo:rustc-env=TSK_PACKAGE_VERSION={version}");

    copy_dlls(&bin_dir, &out_dir, &string_list(&manifest, "dlls"));

    #[cfg(feature = "bindgen")]
    generate_bindings(&include_dir, &manifest_dir, &out_dir);
}

fn find_package(manifest_dir: &Path) -> PathBuf {
    if let Some(path) = env::var_os("TSK_NUGET_PACKAGE") {
        let path = PathBuf::from(path);
        assert!(path.is_file(), "tsk-sys: TSK_NUGET_PACKAGE={} does not exist", path.display());
        return path;
    }
    let feed = env::var_os("TSK_NUGET_FEED")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("..").join("..").join("sleuthkit").join("win32").join("nuget-local"));
    println!("cargo:rerun-if-changed={}", feed.display());

    let prefix = format!("{PACKAGE_ID}.");
    let entries = fs::read_dir(&feed).unwrap_or_else(|e| {
        panic!(
            "tsk-sys: cannot read NuGet feed {}: {e}. Build the package with \
             sleuthkit/win32/libtsk-nuget/build-libtsk-nuget.ps1 or set TSK_NUGET_FEED / TSK_NUGET_PACKAGE.",
            feed.display()
        )
    });
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let version = name.strip_prefix(&prefix)?.strip_suffix(".nupkg")?;
            let version: Vec<u64> = version.split('.').map(str::parse).collect::<Result<_, _>>().ok()?;
            Some((version, entry.path()))
        })
        .max()
        .map(|(_, path)| path)
        .unwrap_or_else(|| panic!("tsk-sys: no {PACKAGE_ID}.*.nupkg found in {}", feed.display()))
}

fn extract_package(nupkg: &Path, target: &Path) -> io::Result<()> {
    // Skip extracting when the same package file was extracted before
    let meta = fs::metadata(nupkg)?;
    let stamp = format!("{}|{}|{:?}", nupkg.display(), meta.len(), meta.modified()?);
    let stamp_file = target.join(".extracted");
    if fs::read_to_string(&stamp_file).is_ok_and(|s| s == stamp) {
        return Ok(());
    }
    if target.exists() {
        fs::remove_dir_all(target)?;
    }
    let mut archive = zip::ZipArchive::new(fs::File::open(nupkg)?).map_err(io::Error::other)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(io::Error::other)?;
        // Packages built with .NET Framework may use "\" as separator
        let name = entry.name().map_err(io::Error::other)?.replace('\\', "/");
        if name.ends_with('/') {
            continue;
        }
        let relative: PathBuf = name.split('/').collect();
        if relative.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return Err(io::Error::other(format!("invalid path in package: {name}")));
        }
        let path = target.join(relative);
        fs::create_dir_all(path.parent().unwrap())?;
        io::copy(&mut entry, &mut fs::File::create(&path)?)?;
    }
    fs::write(stamp_file, stamp)
}

fn read_manifest(path: &Path) -> serde_json::Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("tsk-sys: cannot read {}: {e}", path.display()));
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .unwrap_or_else(|e| panic!("tsk-sys: invalid {}: {e}", path.display()))
}

fn string_list(manifest: &serde_json::Value, key: &str) -> Vec<String> {
    manifest[key]
        .as_array()
        .map(|values| values.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// Copies the runtime DLLs next to the binaries, tests and examples of the
/// current profile (OUT_DIR is target/<profile>/build/tsk-sys-<hash>/out).
fn copy_dlls(bin_dir: &Path, out_dir: &Path, dlls: &[String]) {
    let Some(profile_dir) = out_dir.ancestors().nth(3) else { return };
    for dir in [profile_dir.to_path_buf(), profile_dir.join("deps"), profile_dir.join("examples")] {
        if fs::create_dir_all(&dir).is_err() {
            continue;
        }
        for dll in dlls {
            let target = dir.join(dll);
            if let Err(e) = fs::copy(bin_dir.join(dll), &target) {
                // A running process may hold the DLL open; an existing copy is fine then
                if !target.exists() {
                    println!("cargo:warning=tsk-sys: cannot copy {dll} to {}: {e}", dir.display());
                }
            }
        }
    }
}

#[cfg(feature = "bindgen")]
fn generate_bindings(include_dir: &Path, manifest_dir: &Path, out_dir: &Path) {
    let bindings = bindgen::Builder::default()
        .header(manifest_dir.join("wrapper.h").to_string_lossy())
        .clang_arg(format!("-I{}", include_dir.display()))
        .clang_arg("--target=x86_64-pc-windows-msvc")
        .clang_arg("-xc")
        .allowlist_function("tsk_.*")
        // Declared in tsk_fs.h but not implemented by libtsk 4.15; open the
        // file system on the pool volume image (get_img_info) instead
        .blocklist_function("tsk_fs_open_pool(_decrypt)?")
        .allowlist_type("(TSK|tsk)_.*")
        .allowlist_var("(TSK|tsk)_.*")
        .default_enum_style(bindgen::EnumVariation::Consts)
        .prepend_enum_name(false)
        .derive_default(true)
        .derive_debug(true)
        .layout_tests(true)
        .generate_comments(true)
        .formatter(bindgen::Formatter::Rustfmt)
        .generate()
        .expect("tsk-sys: bindgen failed");
    let generated = out_dir.join("bindings.rs");
    bindings.write_to_file(&generated).expect("tsk-sys: cannot write bindings");
    if env::var_os("TSK_SYS_UPDATE_BINDINGS").is_some_and(|v| v == "1") {
        fs::copy(&generated, manifest_dir.join("src").join("bindings.rs")).expect("tsk-sys: cannot update src/bindings.rs");
    }
}

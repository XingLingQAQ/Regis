use flate2::{Compression, write::ZlibEncoder};
use std::{
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

const PAYLOAD_MAGIC: &[u8; 8] = b"RGISPK01";
const PAYLOAD_FILES: &[&str] = &["regis.exe", "regis.com", "LICENSE", "README.md"];

fn main() {
    println!("cargo:rerun-if-changed=regis-setup.rc");
    println!("cargo:rerun-if-changed=../../assets/regis.ico");
    println!("cargo:rerun-if-env-changed=REGIS_SETUP_PAYLOAD_DIR");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    build_payload(&out_dir);

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        compile_resources(&out_dir);
    }
}

fn build_payload(out_dir: &Path) {
    let payload_path = out_dir.join("payload.bin");
    let file = File::create(&payload_path).expect("create payload.bin");
    let mut encoder = ZlibEncoder::new(file, Compression::best());
    encoder.write_all(PAYLOAD_MAGIC).expect("write magic");
    encoder
        .write_all(&(PAYLOAD_FILES.len() as u32).to_le_bytes())
        .expect("write count");

    let payload_dir = env::var_os("REGIS_SETUP_PAYLOAD_DIR")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty());

    for &name in PAYLOAD_FILES {
        let bytes = match &payload_dir {
            Some(dir) => {
                let src = dir.join(name);
                println!("cargo:rerun-if-changed={}", src.display());
                fs::read(&src).unwrap_or_else(|e| {
                    panic!(
                        "REGIS_SETUP_PAYLOAD_DIR is set, but failed to read {}: {e}",
                        src.display()
                    )
                })
            }
            None => placeholder_bytes(name),
        };
        let name_bytes = name.as_bytes();
        encoder
            .write_all(&(name_bytes.len() as u16).to_le_bytes())
            .expect("write name len");
        encoder.write_all(name_bytes).expect("write name");
        encoder
            .write_all(&(bytes.len() as u64).to_le_bytes())
            .expect("write data len");
        encoder.write_all(&bytes).expect("write data");
    }

    encoder.finish().expect("finish payload compression");
}

fn placeholder_bytes(name: &str) -> Vec<u8> {
    format!("Regis placeholder payload for {name}\n").into_bytes()
}

fn compile_resources(out_dir: &Path) {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let rc_file = manifest_dir.join("regis-setup.rc");
    let res_file = out_dir.join("regis-setup.res");
    let rc_exe = find_rc_exe().expect("Windows SDK rc.exe not found");

    let status = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status()
        .unwrap_or_else(|e| panic!("failed to invoke {}: {e}", rc_exe.display()));
    assert!(status.success(), "rc.exe failed with status {status}");

    println!(
        "cargo:rustc-link-arg-bin=regis-setup={}",
        res_file.display()
    );
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path) = env::var("RC") {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Ok(paths) = env::var("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86") {
        "x86"
    } else {
        "x64"
    };
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = fs::read_dir(kits_bin)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path().join(arch).join("rc.exe")))
        .filter(|p| p.is_file())
        .collect();
    versions.sort();
    versions.pop()
}

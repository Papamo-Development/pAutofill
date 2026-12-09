//! On Windows, puts the app icon and version details into pautofill.exe. The icon is resource
//! 1, which is where the window toolkit and the notification-area icon look for it.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.png");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    #[cfg(windows)]
    windows::resources();
}

#[cfg(windows)]
mod windows {
    use std::{fs, path::PathBuf};

    /// An icon file holding the PNG as it is, which Windows reads from Vista on.
    fn icon(png: &[u8]) -> Vec<u8> {
        // The width and height sit in the PNG's header; 0 in an icon entry means 256.
        let side = |at: usize| {
            let size = u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
            u8::try_from(size).unwrap_or(0)
        };
        let length = u32::try_from(png.len()).expect("icon under 4 GiB");
        let mut file = Vec::with_capacity(22 + png.len());
        file.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
        file.extend_from_slice(&[side(16), side(20), 0, 0]);
        file.extend_from_slice(&1_u16.to_le_bytes());
        file.extend_from_slice(&32_u16.to_le_bytes());
        file.extend_from_slice(&length.to_le_bytes());
        file.extend_from_slice(&22_u32.to_le_bytes());
        file.extend_from_slice(png);
        file
    }

    pub fn resources() {
        let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
        let png = fs::read("assets/icon.png").expect("assets/icon.png");
        fs::write(out.join("pautofill.ico"), icon(&png)).expect("write the icon");

        let version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
        let numbers: Vec<u16> = version
            .split(['.', '-', '+'])
            .take(3)
            .map(|part| part.parse().unwrap_or(0))
            .collect();
        let (major, minor, patch) = (numbers[0], numbers[1], numbers[2]);
        let script = format!(
            r#"#include <winver.h>
1 ICON "pautofill.ico"
VS_VERSION_INFO VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS VOS_NT_WINDOWS32
FILETYPE VFT_APP
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Papamo Software"
      VALUE "FileDescription", "pAutofill"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "pautofill"
      VALUE "OriginalFilename", "pautofill.exe"
      VALUE "ProductName", "pAutofill"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
        );
        let rc = out.join("pautofill.rc");
        fs::write(&rc, script).expect("write the resource script");
        embed_resource::compile(&rc, embed_resource::NONE)
            .manifest_optional()
            .expect("compile the resources");
    }
}

//! Reads the files a person imports authenticators from, as the extension's popup does: QR
//! images are decoded, backups and CSV exports read as text, and each goes through
//! `pautofill_core::import`.
use pautofill_core::import::{self, Imported};
use pautofill_core::totp::TotpError;
use std::path::Path;

const TOO_LARGE: &str = "Use files under 8 MB each and 32 MB total.";
const NO_QR: &str = "No QR code found. Choose a clear image of the entire QR code.";
const UNREADABLE: &str =
    "Could not read the selected file. Choose a valid QR image or decrypted backup.";
const ONE_PUX: &str =
    "Import 1Password's .1pux file in the browser extension, or its decrypted export.data here.";
const NOTHING: &str = "No supported time-based accounts found.";

/// What a set of files held, together.
#[derive(Debug, Default)]
pub struct Found {
    pub entries: Vec<pautofill_core::totp::Entry>,
    pub skipped: usize,
    /// Transfer parts read, such as `1/2`.
    pub parts: Vec<String>,
}

/// Reads every file. Fails with the message to show when one cannot be read or nothing in them
/// is a time-based authenticator.
pub fn read(paths: &[impl AsRef<Path>]) -> Result<Found, String> {
    let mut total = 0;
    for path in paths {
        let size = std::fs::metadata(path)
            .map_err(|_| UNREADABLE.to_owned())?
            .len();
        total += size;
        if size > 8 * 1024 * 1024 || total > 32 * 1024 * 1024 {
            return Err(TOO_LARGE.to_owned());
        }
    }
    let mut found = Found::default();
    for path in paths {
        let path = path.as_ref();
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let inputs = match extension.as_str() {
            "1pux" => return Err(ONE_PUX.to_owned()),
            "json" | "2fas" | "txt" | "csv" => {
                vec![std::fs::read_to_string(path).map_err(|_| UNREADABLE.to_owned())?]
            }
            _ => qr_texts(&std::fs::read(path).map_err(|_| UNREADABLE.to_owned())?)?,
        };
        for input in inputs {
            let Imported {
                entries,
                skipped,
                part,
            } = import::import(&input, "Authenticator").map_err(|e| match e {
                TotpError::Input(message) => message.to_owned(),
                TotpError::Malformed => UNREADABLE.to_owned(),
            })?;
            found.entries.extend(entries);
            found.skipped += skipped;
            if let Some((part, total)) = part.filter(|&(_, total)| total > 1) {
                found.parts.push(format!("{part}/{total}"));
            }
        }
    }
    if found.entries.is_empty() {
        return Err(NOTHING.to_owned());
    }
    Ok(found)
}

/// The text of every QR code in an image, scaled down to 1,600 pixels as the extension does.
fn qr_texts(bytes: &[u8]) -> Result<Vec<String>, String> {
    let image = image::load_from_memory(bytes).map_err(|_| UNREADABLE.to_owned())?;
    let image = if image.width().max(image.height()) > 1600 {
        image.resize(1600, 1600, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let mut prepared = rqrr::PreparedImage::prepare(image.to_luma8());
    let texts: Vec<String> = prepared
        .detect_grids()
        .into_iter()
        .filter_map(|grid| grid.decode().ok().map(|(_, text)| text))
        .collect();
    if texts.is_empty() {
        return Err(NO_QR.to_owned());
    }
    Ok(texts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_backups_and_refuses_what_it_cannot() {
        let dir = std::env::temp_dir().join(format!("pautofill-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let backup = dir.join("backup.json");
        std::fs::write(
            &backup,
            r#"{"items":[{"name":"Mail","login":{"totp":"JBSWY3DPEHPK3PXP"}},{"name":"x","login":{}}]}"#,
        )
        .unwrap();
        let found = read(&[&backup]).unwrap();
        assert_eq!(found.entries.len(), 1);
        assert_eq!(found.skipped, 1);

        let picture = dir.join("blank.png");
        image::GrayImage::from_pixel(64, 64, image::Luma([255]))
            .save(&picture)
            .unwrap();
        assert_eq!(read(&[&picture]).unwrap_err(), NO_QR);

        let link = "otpauth://totp/Shop:me?secret=JBSWY3DPEHPK3PXP";
        let code = qrcode::QrCode::new(link)
            .unwrap()
            .render::<image::Luma<u8>>()
            .build();
        let qr = dir.join("qr.png");
        code.save(&qr).unwrap();
        let found = read(&[&qr]).unwrap();
        assert_eq!(found.entries[0].name, "Shop:me");
        assert_eq!(read(&[dir.join("a.1pux")]).unwrap_err(), UNREADABLE);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

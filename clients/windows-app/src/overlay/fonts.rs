//! The three open-licence faces a person can pick for the question pill
//! (Settings > Appearance > Font), from `clients/windows-app/fonts/`. They
//! are compiled into heffy.exe and loaded as a private DirectWrite font
//! collection from memory: nothing is installed into Windows and no font
//! file is read at run time. The installer ships the same files with their
//! SIL Open Font License texts (`fonts\<family>\OFL.txt`), and
//! THIRD-PARTY-NOTICES.txt names them.
//!
//! Each file is the variable font exactly as Google Fonts publishes it
//! (`github.com/google/fonts`, `ofl/<family>/`), renamed without the
//! brackets, and pinned here by SHA-256: a test fails if a byte changes.

use super::theme::FontChoice;

pub struct FontFile {
    pub choice: FontChoice,
    /// Folder under `clients/windows-app/fonts/`.
    pub folder: &'static str,
    pub file: &'static str,
    pub bytes: &'static [u8],
    /// SHA-256 of `bytes`, lower-case hex.
    pub sha256: &'static str,
    /// Where the file came from.
    pub source: &'static str,
}

pub const FILES: [FontFile; 3] = [
    FontFile {
        choice: FontChoice::Atkinson,
        folder: "atkinson-hyperlegible",
        file: "AtkinsonHyperlegibleNext-wght.ttf",
        bytes: include_bytes!("../../fonts/atkinson-hyperlegible/AtkinsonHyperlegibleNext-wght.ttf"),
        sha256: "5a455d1cfa099b601ab70751bb9673e8fe1854dc4500c80e1a220d0d75e31745",
        source: "https://github.com/google/fonts/blob/main/ofl/atkinsonhyperlegiblenext/AtkinsonHyperlegibleNext%5Bwght%5D.ttf",
    },
    FontFile {
        choice: FontChoice::Lexend,
        folder: "lexend",
        file: "Lexend-wght.ttf",
        bytes: include_bytes!("../../fonts/lexend/Lexend-wght.ttf"),
        sha256: "3add53e641fbc81da64da4bb254285e2831b52b029527bc0714e2b9610832ee6",
        source: "https://github.com/google/fonts/blob/main/ofl/lexend/Lexend%5Bwght%5D.ttf",
    },
    FontFile {
        choice: FontChoice::SourceSans,
        folder: "source-sans-3",
        file: "SourceSans3-wght.ttf",
        bytes: include_bytes!("../../fonts/source-sans-3/SourceSans3-wght.ttf"),
        sha256: "042fe2cc0b933e328410d7acbd0aa6a1873dca5aef81875f4bc214b08825c7b9",
        source: "https://github.com/google/fonts/blob/main/ofl/sourcesans3/SourceSans3%5Bwght%5D.ttf",
    },
];

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn sha256(data: &[u8]) -> String {
        use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
        let mut out = [0u8; 32];
        let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
        status.ok().expect("SHA-256 from Windows CNG");
        out.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Every shipped face is the pinned file, sits in its own folder with
    /// its licence, and is one of the faces Settings offers.
    #[test]
    fn every_font_file_is_the_pinned_one_with_its_licence() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts");
        for f in &FILES {
            assert_eq!(sha256(f.bytes), f.sha256, "{} changed", f.file);
            let on_disk = std::fs::read(root.join(f.folder).join(f.file)).expect("the font file");
            assert_eq!(sha256(&on_disk), f.sha256, "{} on disk", f.file);
            let ofl = std::fs::read_to_string(root.join(f.folder).join("OFL.txt")).expect("OFL.txt");
            assert!(ofl.contains("SIL Open Font License, Version 1.1"), "{}", f.folder);
            assert!(f.choice.family().is_some());
        }
        let mut faces: Vec<_> = FILES.iter().map(|f| f.choice).collect();
        faces.push(FontChoice::System);
        assert_eq!(faces.len(), FontChoice::ALL.len());
        assert!(FontChoice::ALL.iter().all(|c| faces.contains(c)));
        // The task's folder names, which the pages read too.
        let folders: Vec<_> = FILES.iter().map(|f| f.folder).collect();
        assert_eq!(folders, ["atkinson-hyperlegible", "lexend", "source-sans-3"]);
    }
}

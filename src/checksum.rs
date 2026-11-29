// SPDX-License-Identifier: GPL-3.0-only

//! Checksums calculated with 7-Zip's `h` command, as in 7-Zip's CRC menu.

/// A hash function of 7-Zip's `-scrc` switch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HashMethod {
    Crc32,
    Crc64,
    Xxh64,
    Md5,
    Sha1,
    Sha256,
    Sha384,
    Sha512,
    Sha3_256,
    Blake2sp,
    /// Every method this 7-Zip has.
    All,
}

impl HashMethod {
    /// In the order of 7-Zip's CRC menu.
    pub const MENU: [Self; 11] = [
        Self::Crc32,
        Self::Crc64,
        Self::Xxh64,
        Self::Md5,
        Self::Sha1,
        Self::Sha256,
        Self::Sha384,
        Self::Sha512,
        Self::Sha3_256,
        Self::Blake2sp,
        Self::All,
    ];

    /// The `-scrc` switch value.
    pub const fn switch(self) -> &'static str {
        match self {
            Self::Crc32 => "CRC32",
            Self::Crc64 => "CRC64",
            Self::Xxh64 => "XXH64",
            Self::Md5 => "MD5",
            Self::Sha1 => "SHA1",
            Self::Sha256 => "SHA256",
            Self::Sha384 => "SHA384",
            Self::Sha512 => "SHA512",
            Self::Sha3_256 => "SHA3-256",
            Self::Blake2sp => "BLAKE2sp",
            Self::All => "*",
        }
    }

    /// The name shown in menus. "*" is the label 7-Zip uses for all methods.
    pub fn label(self) -> String {
        match self {
            Self::All => crate::fl!("checksum-all"),
            other => display_name(other.switch()),
        }
    }
}

/// "SHA256" as "SHA-256", the way 7-Zip's menu writes the names.
pub fn display_name(name: &str) -> String {
    match name {
        "CRC32" => "CRC-32".into(),
        "CRC64" => "CRC-64".into(),
        "SHA1" => "SHA-1".into(),
        "SHA256" => "SHA-256".into(),
        "SHA384" => "SHA-384".into(),
        "SHA512" => "SHA-512".into(),
        other => other.into(),
    }
}

/// The checksums of one file.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FileHashes {
    /// Relative to the folder the files were selected in.
    pub name: String,
    pub size: Option<u64>,
    /// One value per [`Report::methods`].
    pub values: Vec<String>,
}

/// A sum over several files, such as "SHA-256 for data and names".
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Total {
    pub method: String,
    /// True for the sum that also covers file names.
    pub with_names: bool,
    pub value: String,
}

/// What 7-Zip's `h` command printed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Report {
    /// Method names as 7-Zip writes them ("SHA256").
    pub methods: Vec<String>,
    pub files: Vec<FileHashes>,
    pub folders: u64,
    pub size: u64,
    /// Sums over all files. Only meaningful when there is more than one file.
    pub totals: Vec<Total>,
}

impl Report {
    /// The sums are worth showing: several files, or a folder.
    pub fn has_totals(&self) -> bool {
        (self.files.len() > 1 || self.folders > 0) && !self.totals.is_empty()
    }
}

fn is_rule(line: &str) -> bool {
    line.starts_with('-') && line.chars().all(|c| c == '-' || c == ' ')
}

/// Column `(start, end)` byte ranges of a rule line like `-------- ----  ----`.
fn columns(rule: &str) -> Vec<(usize, usize)> {
    let mut columns = Vec::new();
    let mut start = None;
    for (i, c) in rule.char_indices() {
        match (c, start) {
            ('-', None) => start = Some(i),
            (' ', Some(s)) => {
                columns.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        columns.push((s, rule.len()));
    }
    columns
}

/// Parses the stdout of `7zz h -scrc<method>` (with progress sent elsewhere).
pub fn parse(output: &str) -> Report {
    let lines: Vec<&str> = output.lines().collect();
    let mut report = Report::default();

    // The table: a header, a rule, a row per file and folder, a rule and the sums
    if let Some(rule_at) = lines.iter().position(|l| is_rule(l))
        && rule_at > 0
    {
        let cols = columns(lines[rule_at]);
        // Hashes, then size and name
        let hash_count = cols.len().saturating_sub(2);
        report.methods = lines[rule_at - 1]
            .split_whitespace()
            .take(hash_count)
            .map(str::to_string)
            .collect();
        let field = |row: &str, (start, end): (usize, usize)| {
            row.get(start..end.min(row.len()))
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        for row in lines[rule_at + 1..].iter().take_while(|l| !is_rule(l)) {
            if row.trim().is_empty() || cols.len() < 2 {
                continue;
            }
            let values: Vec<String> = cols[..hash_count].iter().map(|&c| field(row, c)).collect();
            let (name_start, _) = cols[cols.len() - 1];
            let name = row.get(name_start..).unwrap_or_default().trim_end();
            if values.iter().all(String::is_empty) || name.ends_with('/') {
                // A folder
                continue;
            }
            report.files.push(FileHashes {
                name: name.to_string(),
                size: field(row, cols[cols.len() - 2]).parse().ok(),
                values,
            });
        }
    }

    for line in &lines {
        if let Some(value) = line.strip_prefix("Folders:") {
            report.folders = value.trim().parse().unwrap_or(0);
        } else if let Some(value) = line.strip_prefix("Size:") {
            report.size = value.trim().parse().unwrap_or(0);
        } else if let Some((label, value)) = line.split_once(':') {
            let (method, with_names) = if let Some(m) = label.strip_suffix("for data and names") {
                (m, true)
            } else if let Some(m) = label.strip_suffix("for data") {
                (m, false)
            } else {
                continue;
            };
            report.totals.push(Total {
                method: method.trim().to_string(),
                with_names,
                value: value.trim().to_string(),
            });
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE_FILE: &str = "
7-Zip 26.04 (x64) : Copyright (c) 1999-2026 Igor Pavlov : 2026-01-01

Scanning
1 file, 5 bytes (1 KiB)

SHA256                                                                    Size  Name
---------------------------------------------------------------- -------------  ------------
2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824             5  hello world.txt
---------------------------------------------------------------- -------------  ------------
2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824             5

Size: 5

SHA256 for data:              2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824

Everything is Ok
";

    const FOLDER: &str = "
CRC32    MD5                                       Size  Name
-------- -------------------------------- -------------  ------------
3610A686 5d41402abc4b2a76b9719d911017c592             5  a.txt
                                                         d/
8CDC1683 9dd4e461268c8034f5c8564e155c67a6             1  d/b
-------- -------------------------------- -------------  ------------
C2ECBD09-00000000 9dd4e461268c8034f5c8564e155c67a6-00000000             6

Folders: 1
Files: 2
Size: 6

CRC32  for data:              C2ECBD09-00000000
CRC32  for data and names:    C1C0CDA3-00000001

MD5    for data:              e6ae1e5a6ec88f2b7cd8b7bb4b4c3c7c-00000000
MD5    for data and names:    0e7a7ef8d1b1f0b1d6d7a5e4b9b2a2c1-00000001

Everything is Ok
";

    #[test]
    fn one_file() {
        let report = parse(ONE_FILE);
        assert_eq!(report.methods, ["SHA256"]);
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.files[0].name, "hello world.txt");
        assert_eq!(report.files[0].size, Some(5));
        assert_eq!(
            report.files[0].values,
            ["2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"]
        );
        assert!(!report.has_totals());
    }

    #[test]
    fn folder_with_two_methods() {
        let report = parse(FOLDER);
        assert_eq!(report.methods, ["CRC32", "MD5"]);
        let names: Vec<&str> = report.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["a.txt", "d/b"]);
        assert_eq!(report.files[1].values[0], "8CDC1683");
        assert_eq!(report.folders, 1);
        assert_eq!(report.size, 6);
        assert!(report.has_totals());
        assert_eq!(report.totals.len(), 4);
        assert_eq!(report.totals[1].method, "CRC32");
        assert!(report.totals[1].with_names);
        assert_eq!(report.totals[1].value, "C1C0CDA3-00000001");
    }

    #[test]
    fn labels() {
        assert_eq!(HashMethod::Sha3_256.label(), "SHA3-256");
        assert_eq!(HashMethod::All.label(), "* (All)");
        assert_eq!(HashMethod::Crc32.label(), "CRC-32");
        assert_eq!(display_name("BLAKE2sp"), "BLAKE2sp");
    }
}

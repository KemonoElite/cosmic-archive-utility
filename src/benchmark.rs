// SPDX-License-Identifier: GPL-3.0-only

//! 7-Zip's Benchmark: `7zz b` measures LZMA compression and decompression speed and
//! rates the CPU in MIPS, pass after pass, as the Tools → Benchmark window of 7-Zip
//! File Manager does.

use std::path::PathBuf;
use std::process::Stdio;

use cosmic::iced::futures::{SinkExt, Stream};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

/// Dictionary sizes offered, in MiB, as 7-Zip's Benchmark window lists them.
pub const DICTIONARY_SIZES: [u32; 10] = [2, 4, 8, 16, 32, 64, 128, 256, 512, 1024];
pub const DEFAULT_DICTIONARY: u32 = 32;
/// Number of passes offered.
pub const PASSES: [u32; 9] = [1, 2, 3, 5, 10, 20, 50, 100, 1000];
pub const DEFAULT_PASSES: u32 = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Options {
    /// Dictionary size in MiB.
    pub dictionary: u32,
    pub threads: u32,
    pub passes: u32,
}

/// Hardware threads of this computer, the default number of benchmark threads.
pub fn hardware_threads() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as u32)
}

/// Speed and rating of one direction in one pass, or their average.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stat {
    /// KiB/s.
    pub speed: f64,
    /// CPU usage in percent of one thread.
    pub usage: f64,
    /// Rating per 100% of usage, in MIPS.
    pub rating_per_usage: f64,
    /// Rating in MIPS.
    pub rating: f64,
}

impl Stat {
    fn parse(fields: &[&str]) -> Option<Self> {
        let number = |i: usize| fields.get(i)?.parse::<f64>().ok();
        Some(Self {
            speed: number(0)?,
            usage: number(1)?,
            rating_per_usage: number(2)?,
            rating: number(3)?,
        })
    }

    fn mean(stats: impl Iterator<Item = Self>) -> Option<Self> {
        let mut sum = Self::default();
        let mut count = 0.0;
        for stat in stats {
            sum.speed += stat.speed;
            sum.usage += stat.usage;
            sum.rating_per_usage += stat.rating_per_usage;
            sum.rating += stat.rating;
            count += 1.0;
        }
        (count > 0.0).then(|| Self {
            speed: sum.speed / count,
            usage: sum.usage / count,
            rating_per_usage: sum.rating_per_usage / count,
            rating: sum.rating / count,
        })
    }
}

/// Everything 7-Zip printed so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// "7-Zip 24.09 (x64)".
    pub version: String,
    pub cpu: String,
    /// "1T CPU Freq (MHz): …" lines.
    pub frequencies: Vec<String>,
    pub ram_size_mb: Option<u64>,
    pub ram_usage_mb: Option<u64>,
    /// One per test, in order: the dictionary size as a power of two ("25" for
    /// 32 MiB), compressing and decompressing. Each pass tests the dictionary
    /// sizes from 4 MiB up to the one chosen.
    pub tests: Vec<(u32, Stat, Stat)>,
    /// 7-Zip's own averages, once it is done.
    pub average: Option<(Stat, Stat)>,
    /// 7-Zip's total: usage, rating per usage and rating, once it is done.
    pub total: Option<Stat>,
    after_page_size: bool,
}

impl Report {
    /// The last test, 7-Zip's "Current" line.
    pub fn current(&self) -> Option<(Stat, Stat)> {
        self.tests.last().map(|t| (t.1, t.2))
    }

    /// The average of the tests so far, 7-Zip's "Resulting" line.
    pub fn resulting(&self) -> Option<(Stat, Stat)> {
        self.average.or_else(|| {
            Some((
                Stat::mean(self.tests.iter().map(|t| t.1))?,
                Stat::mean(self.tests.iter().map(|t| t.2))?,
            ))
        })
    }

    /// Passes finished: a pass ends with the test of the chosen dictionary size.
    pub fn passes_done(&self, dictionary_mb: u32) -> usize {
        let last = dictionary_mb.max(1).ilog2() + 20;
        let done = self.tests.iter().filter(|t| t.0 == last).count();
        if done == 0 && self.average.is_some() {
            // 7-Zip used a smaller largest size, as when memory is short
            let top = self.tests.iter().map(|t| t.0).max();
            return self.tests.iter().filter(|t| Some(t.0) == top).count();
        }
        done
    }

    /// The mean of compressing and decompressing, 7-Zip's "Total Rating".
    pub fn total_rating(&self) -> Option<Stat> {
        self.total.or_else(|| {
            let (compress, decompress) = self.resulting()?;
            Stat::mean([compress, decompress].into_iter()).map(|s| Stat { speed: 0.0, ..s })
        })
    }

    /// Takes in one line of `7zz b` output.
    pub fn push_line(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.version.is_empty() && trimmed.starts_with("7-Zip") {
            self.version = trimmed.split(" : ").next().unwrap_or(trimmed).to_string();
        } else if trimmed.starts_with("PageSize:") {
            // The processor is named on the next line
            self.after_page_size = true;
            return;
        } else if trimmed.contains("CPU Freq") {
            self.frequencies.push(collapse_spaces(trimmed));
        } else if let Some(rest) = trimmed.strip_prefix("RAM size:") {
            self.ram_size_mb = first_number(rest);
        } else if let Some(rest) = trimmed.strip_prefix("RAM usage:") {
            self.ram_usage_mb = first_number(rest);
        } else if let Some(rest) = trimmed.strip_prefix("Tot:") {
            let fields: Vec<&str> = rest.split_whitespace().collect();
            let number = |i: usize| fields.get(i).and_then(|f| f.parse::<f64>().ok());
            if let (Some(usage), Some(rating_per_usage), Some(rating)) =
                (number(0), number(1), number(2))
            {
                self.total = Some(Stat {
                    speed: 0.0,
                    usage,
                    rating_per_usage,
                    rating,
                });
            }
        } else if let Some((label, rest)) = trimmed.split_once(':')
            && let Some((left, right)) = rest.split_once('|')
        {
            let left: Vec<&str> = left.split_whitespace().collect();
            let right: Vec<&str> = right.split_whitespace().collect();
            if let (Some(compress), Some(decompress)) = (Stat::parse(&left), Stat::parse(&right)) {
                if label == "Avr" {
                    self.average = Some((compress, decompress));
                } else if let Ok(dictionary) = label.parse::<u32>() {
                    self.tests.push((dictionary, compress, decompress));
                }
            }
        } else if self.after_page_size && self.cpu.is_empty() {
            self.cpu = trimmed.to_string();
        }
        self.after_page_size = false;
    }
}

fn first_number(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse().ok()
}

fn collapse_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a running benchmark reports.
#[derive(Clone, Debug)]
pub enum Event {
    Update(Box<Report>),
    /// 7-Zip exited; an error message if it failed.
    Finished(Result<(), String>),
}

/// `stdbuf`, which makes 7-Zip write each line as it finishes it: into a pipe it
/// otherwise holds everything back until it exits.
fn stdbuf() -> Option<PathBuf> {
    option_env!("ARCHIVE_UTILITY_STDBUF")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .or_else(|| which::which("stdbuf").ok())
}

/// Runs `7zz b` and reports after every line it prints. Dropping the stream (the
/// Stop button aborts its task) kills 7-Zip.
pub fn run(bin: PathBuf, options: Options) -> impl Stream<Item = Event> {
    cosmic::iced::stream::channel(16, async move |mut sender| {
        let mut command = match stdbuf() {
            Some(stdbuf) => {
                let mut command = Command::new(stdbuf);
                command.arg("-oL").arg(&bin);
                command
            }
            None => Command::new(&bin),
        };
        let child = command
            .arg("b")
            .arg(options.passes.to_string())
            .arg(format!("-mmt{}", options.threads))
            .arg(format!("-md{}m", options.dictionary))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(err) => {
                let _ = sender
                    .send(Event::Finished(Err(format!("{}: {err}", bin.display()))))
                    .await;
                return;
            }
        };

        let mut report = Report::default();
        if let Some(stdout) = child.stdout.take() {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                report.push_line(&line);
                if sender
                    .send(Event::Update(Box::new(report.clone())))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
        let mut errors = String::new();
        if let Some(stderr) = child.stderr.take() {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    errors.push_str(line.trim());
                    errors.push('\n');
                }
            }
        }
        let result = match child.wait().await {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(if errors.is_empty() {
                status.to_string()
            } else {
                errors.trim_end().to_string()
            }),
            Err(err) => Err(err.to_string()),
        };
        let _ = sender.send(Event::Finished(result)).await;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = "
7-Zip 23.01 (x64) : Copyright (c) 1999-2023 Igor Pavlov : 2023-06-20
 64-bit locale=C.UTF-8 Threads:2 OPEN_MAX:20000

 mt4 d22
Compiler: 13.2.0 GCC 13.2.0: SSE2
Linux : 6.18.44 : #1 SMP PREEMPT_DYNAMIC @0 : x86_64
PageSize:4KB THP:madvise hwcap:6 hwcap2:2
Intel(R) Xeon(R) Processor @ 2.30GHz (A06D1)

1T CPU Freq (MHz):  4007  4020  3850  3904  3929  3727  3831
1T CPU Freq (MHz): 101% 3825   101% 3825

RAM size:    8023 MB,  # CPU hardware threads:   2
RAM usage:    130 MB,  # Benchmark threads:      4

                       Compressing  |                  Decompressing
Dict     Speed Usage    R/U Rating  |      Speed Usage    R/U Rating
         KiB/s     %   MIPS   MIPS  |      KiB/s     %   MIPS   MIPS

22:      15076   197   7448  14667  |      95811   197   4142   8174
22:      15000   199   7400  14600  |      96000   198   4150   8200
----------------------------------  | ------------------------------
Avr:     15038   198   7424  14633  |      95905   197   4146   8187
Tot:             198   5785  11410
";

    #[test]
    fn parses_benchmark_output() {
        let mut report = Report::default();
        for line in OUTPUT.lines() {
            report.push_line(line);
        }
        assert_eq!(report.version, "7-Zip 23.01 (x64)");
        assert_eq!(report.cpu, "Intel(R) Xeon(R) Processor @ 2.30GHz (A06D1)");
        assert_eq!(report.frequencies.len(), 2);
        assert_eq!(
            report.frequencies[0],
            "1T CPU Freq (MHz): 4007 4020 3850 3904 3929 3727 3831"
        );
        assert_eq!(report.ram_size_mb, Some(8023));
        assert_eq!(report.ram_usage_mb, Some(130));
        assert_eq!(report.tests.len(), 2);
        assert_eq!(report.passes_done(4), 2);
        let (compress, decompress) = report.current().unwrap();
        assert!((compress.speed - 15000.0).abs() < f64::EPSILON);
        assert!((decompress.rating - 8200.0).abs() < f64::EPSILON);
        // 7-Zip's own average and total win once printed
        let (compress, _) = report.resulting().unwrap();
        assert!((compress.speed - 15038.0).abs() < f64::EPSILON);
        let total = report.total_rating().unwrap();
        assert!((total.rating - 11410.0).abs() < f64::EPSILON);
    }

    #[test]
    fn averages_while_running() {
        let mut report = Report::default();
        // Up to the second pass: no averages from 7-Zip yet
        for line in OUTPUT.lines().take_while(|l| !l.starts_with("---")) {
            report.push_line(line);
        }
        assert!(report.average.is_none());
        // Rows for 4 MiB only: with 32 MiB chosen no pass is done yet
        assert_eq!(report.passes_done(32), 0);
        let (compress, decompress) = report.resulting().unwrap();
        assert!((compress.speed - 15038.0).abs() < f64::EPSILON);
        assert!((decompress.speed - 95905.5).abs() < f64::EPSILON);
        let total = report.total_rating().unwrap();
        assert!((total.rating - (14633.5 + 8187.0) / 2.0).abs() < 1e-9);
    }
}

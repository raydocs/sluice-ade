//! Local extraction. Only an explicit analysis session shares evidence with ChatGPT.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use super::File;

async fn read(tool: &str, args: &[&str], path: &Path) -> Result<String, String> {
    let mut cmd = Command::new(tool);
    cmd.current_dir(path.parent().ok_or("Missing attachment folder")?)
        .env("LC_ALL", "C")
        .env("OMP_THREAD_LIMIT", "1")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if tool == "tesseract" {
        cmd.arg(path).arg("stdout").args(args);
    } else {
        cmd.args(args).arg(path);
        if tool == "pdftotext" {
            cmd.arg("-");
        }
        if tool == "pdftoppm" {
            cmd.arg("scan");
        }
    }
    let output = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| format!("{tool} timed out"))?
        .map_err(|e| format!("{tool}: {e}"))?;
    if !output.status.success() {
        return Err(format!("{tool} failed"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn ocr(path: &Path) -> Result<String, String> {
    let text = read("tesseract", &["-l", "eng+chi_sim", "--psm", "6"], path).await?;
    if text.trim().is_empty() {
        return Err("no readable text".into());
    }
    Ok(text)
}

async fn scan(path: &Path, page: usize) -> Result<String, String> {
    let n = page.to_string();
    read(
        "pdftoppm",
        &["-f", &n, "-l", &n, "-scale-to", "2200", "-singlefile", "-png"],
        path,
    )
    .await?;
    ocr(&path.with_file_name("scan.png")).await
}

fn normalized(s: &str) -> String {
    s.split_whitespace().collect::<String>().to_lowercase()
}

fn fields(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|line| {
        let (label, value) = line.split_once([':', '：', '='])?;
        let (label, value) = (label.trim(), value.trim());
        (!label.is_empty() && !value.is_empty() && label.chars().count() <= 80).then_some((label, value))
    })
}

#[derive(Default)]
pub(super) struct Report {
    fields: Vec<(String, String)>,
    pub sources: Vec<(String, String)>,
    pub warnings: Vec<String>,
}

impl Report {
    pub fn answer(&self, prompt: &str) -> String {
        let question = normalized(prompt);
        let specific = self.fields.iter().any(|(key, _)| question.contains(key));
        if self.fields.is_empty() || prompt.starts_with("/find ") {
            let query = prompt.strip_prefix("/find ").map(normalized);
            let mut excerpts = Vec::new();
            for (source, text) in &self.sources {
                for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
                    let mut start = 0;
                    if let Some(query) = &query {
                        let Some(offset) = normalized(line).find(query) else {
                            continue;
                        };
                        let mut bytes = 0;
                        for (index, ch) in line.chars().enumerate() {
                            if !ch.is_whitespace() {
                                bytes += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
                                if bytes > offset {
                                    start = index.saturating_sub(100);
                                    break;
                                }
                            }
                        }
                    }
                    excerpts.push(format!(
                        "{source} · {}",
                        line.chars().skip(start).take(500).collect::<String>()
                    ));
                    if excerpts.len() == 21 {
                        break;
                    }
                }
                if excerpts.len() == 21 {
                    break;
                }
            }
            if excerpts.is_empty() {
                excerpts.push("No matching passage in readable text.".into());
            } else if excerpts.len() > 20 {
                excerpts[20] = "More passages omitted. Narrow the search with /find <phrase>.".into();
            }
            excerpts.extend(self.warnings.iter().cloned());
            return format!(
                "Local excerpts · /find <phrase> searches the sources\n{}",
                excerpts.join("\n")
            );
        }
        self.fields
            .iter()
            .filter(|(key, _)| !specific || question.contains(key))
            .map(|(_, text)| text.as_str())
            .chain(self.warnings.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub(super) async fn compare(files: &[File]) -> Result<Report, String> {
    let mut warnings = Vec::new();
    let mut claims = Vec::new();
    let mut sources = Vec::new();
    for image in files.iter().filter(|f| f.image()) {
        match ocr(&image.path).await {
            Ok(text) => {
                for (key, value) in fields(&text).take(100) {
                    claims.push((&image.name, key.to_string(), value.to_string()));
                }
                sources.push((format!("{} (OCR)", image.name), text));
            }
            Err(e) => warnings.push(format!("{} unreadable: {e}", image.name)),
        }
    }
    let mut evidence = vec![Vec::new(); claims.len()];
    let mut readable = 0;
    for pdf in files.iter().filter(|f| !f.image()) {
        let extracted = if pdf.pdf {
            read("pdftotext", &["-layout", "-enc", "UTF-8", "-l", "101"], &pdf.path).await
        } else {
            std::fs::read_to_string(&pdf.path)
                .map(|s| s.replace('\x0c', "\n"))
                .map_err(|e| e.to_string())
        };
        let text = match extracted {
            Ok(text) => text,
            Err(e) => {
                warnings.push(format!("{} unreadable: {e}", pdf.name));
                continue;
            }
        };
        for (index, page) in text.split_terminator('\x0c').enumerate() {
            if index >= 100 {
                warnings.push(format!("{}: pages after 100 not checked", pdf.name));
                break;
            }
            let source = if pdf.pdf {
                format!("{} p.{}", pdf.name, index + 1)
            } else {
                pdf.name.clone()
            };
            let scanned;
            let (content, method) = if page.trim().is_empty() {
                if !pdf.pdf {
                    warnings.push(format!("{source} unreadable: empty file"));
                    continue;
                }
                match scan(&pdf.path, index + 1).await {
                    Ok(text) => {
                        scanned = text;
                        (scanned.as_str(), "OCR")
                    }
                    Err(e) => {
                        warnings.push(format!("{source} unreadable: {e}"));
                        continue;
                    }
                }
            } else {
                (page, "text")
            };
            readable += 1;
            sources.push((format!("{source} ({method})"), content.to_owned()));
            for (key, value) in fields(content) {
                let field = normalized(key);
                for (i, (_, label, expected)) in claims.iter().enumerate() {
                    if normalized(label) == field {
                        let same = value == expected;
                        evidence[i].push((same, format!("{source} ({method}): {key}: {value}")));
                    }
                }
            }
        }
    }
    if readable == 0 && files.iter().any(|f| !f.image()) {
        warnings.push("No readable document pages. Cannot verify the screenshot.".into());
        return Err(warnings.join("\n"));
    }
    let mut results = Vec::new();
    for ((name, label, expected), rows) in claims.iter().zip(evidence).filter(|_| readable > 0) {
        let mut report = Vec::new();
        let verdict = match (rows.iter().any(|r| r.0), rows.iter().any(|r| !r.0)) {
            (true, true) => "Conflicting PDF evidence",
            (true, false) => "Match",
            (false, true) => "Mismatch",
            _ if !warnings.is_empty() => "Unverified (incomplete coverage)",
            _ => "Not found",
        };
        report.push(format!("{verdict} · {name} (OCR): {label}: {expected}"));
        for same in [false, true] {
            let mut subset = rows.iter().filter(|row| row.0 == same);
            report.extend(subset.by_ref().take(3).map(|(_, row)| format!("  {row}")));
            let extra = subset.count();
            if extra > 0 {
                report.push(format!("  + {extra} more occurrences"));
            }
        }
        results.push((normalized(label), report.join("\n")));
    }
    Ok(Report {
        fields: results,
        sources,
        warnings,
    })
}

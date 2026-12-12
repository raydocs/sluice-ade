//! Offline field comparison. Never pass document text to a shell, agent, or search service.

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
    warnings: Vec<String>,
}

impl Report {
    pub fn answer(&self, prompt: &str) -> String {
        let question = normalized(prompt);
        let specific = self.fields.iter().any(|(key, _)| question.contains(key));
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
    for image in files.iter().filter(|f| !f.pdf) {
        match ocr(&image.path).await {
            Ok(text) => {
                for (key, value) in fields(&text).take(100) {
                    claims.push((&image.name, key.to_string(), value.to_string()));
                }
            }
            Err(e) => warnings.push(format!("{} unreadable: {e}", image.name)),
        }
    }
    let mut evidence = vec![Vec::new(); claims.len()];
    let mut readable = 0;
    for pdf in files.iter().filter(|f| f.pdf) {
        let text = match read("pdftotext", &["-layout", "-enc", "UTF-8", "-l", "101"], &pdf.path).await {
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
            let source = format!("{} p.{}", pdf.name, index + 1);
            let scanned;
            let (content, method) = if page.trim().is_empty() {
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
    if readable == 0 {
        warnings.push("No readable PDF pages. Cannot verify the screenshot.".into());
        return Err(warnings.join("\n"));
    }
    let mut results = Vec::new();
    for ((name, label, expected), rows) in claims.iter().zip(evidence) {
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
    if results.is_empty() {
        warnings.push("Cannot compare. Attach a screenshot with readable Label: value lines.".into());
        return Err(warnings.join("\n"));
    }
    Ok(Report {
        fields: results,
        warnings,
    })
}

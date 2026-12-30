//! Use installed Tesseract languages for both the text and the selectable
//! word boxes in the PDF. Pictures never leave the computer (#6357).
use crate::win::ocr::{OcrLanguage, OcrOutput, OcrWordBox, join_lines, missing_language_error, normalize_lang};
use std::io::Write;
use std::process::{Command, Stdio};

pub fn available_languages() -> Vec<OcrLanguage> {
    let Ok(result) = Command::new("tesseract").arg("--list-langs").output() else { return Vec::new() };
    if !result.status.success() { return Vec::new(); }
    String::from_utf8_lossy(&result.stdout).lines().skip(1).map(str::trim)
        .filter(|s| !s.is_empty() && *s != "osd" && *s != "equ" && !s.starts_with('-')
            && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
        .map(|code| OcrLanguage { tag: code.into(), display_name: code.into() }).collect()
}

// Tesseract names its language packs with three-letter codes. A profile copied from Windows may still have a locale tag.
fn language_code(tag: &str) -> &str {
    let code = tag.split(['-', '_']).next().unwrap_or_default();
    match code {
        "ru" => "rus", "uk" => "ukr", "ko" => "kor", "tr" => "tur", "en" => "eng",
        "zh" if ["TW", "HK", "MO", "Hant"].iter().any(|r| tag.ends_with(r)) => "chi_tra",
        "zh" => "chi_sim", "ja" => "jpn", "de" => "deu", "fr" => "fra", "es" => "spa", "pt" => "por",
        "it" => "ita", "pl" => "pol", "nl" => "nld", "ar" => "ara", "hi" => "hin", "fa" => "fas",
        _ => tag,
    }
}

fn words(tsv: &str, width: u32, height: u32) -> OcrOutput {
    let mut last = None;
    let mut rows: Vec<String> = Vec::new();
    let mut words = Vec::new();
    for row in tsv.lines() {
        let c: Vec<_> = row.splitn(12, '\t').collect();
        if c.len() != 12 || c[0] != "5" { continue; }
        let text = c[11].trim();
        if text.is_empty() { continue; }
        let [Ok(x), Ok(y), Ok(w), Ok(h)] = [c[6], c[7], c[8], c[9]].map(str::parse::<u32>) else { continue };
        if w == 0 || h == 0 || x.saturating_add(w) > width || y.saturating_add(h) > height { continue; }
        let line = (c[1], c[2], c[3], c[4]);
        if last == Some(line) && let Some(s) = rows.last_mut() {
            s.push(' ');
            s.push_str(text);
        } else {
            rows.push(text.to_string());
            last = Some(line);
        }
        words.push(OcrWordBox { text: text.into(), x: x as f32, y: y as f32, width: w as f32, height: h as f32 });
    }
    OcrOutput { text: join_lines(&rows), words }
}

pub fn recognize_bgra_full(bgra: &[u8], width: u32, height: u32, lang_tag: Option<&str>) -> Result<OcrOutput, String> {
    let len = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4));
    if bgra.is_empty() || len != Some(bgra.len()) { return Err("invalid image buffer".into()); }
    let langs = available_languages();
    let wanted = normalize_lang(lang_tag);
    let find = |tag: &str| langs.iter().find(|l| l.tag == tag).or_else(|| langs.iter().find(|l| l.tag == language_code(tag)));
    let lang = match wanted {
        Some(tag) => find(tag),
        None => crate::i18n::system_tag().as_deref().and_then(find).or_else(|| find("eng")).or_else(|| langs.first()),
    }.ok_or_else(|| missing_language_error(langs.len(), wanted).unwrap_or_default())?;
    let frame = crate::snip::frame::Frame { width, height, bgra: bgra.to_vec() };
    let bytes = crate::snip::encode::png(&frame);
    let mut child = Command::new("tesseract").args(["stdin", "stdout", "-l", &lang.tag, "-c", "tessedit_create_tsv=1"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let wrote = child.stdin.take().ok_or("no OCR input")?.write_all(&bytes);
    let result = child.wait_with_output().map_err(|e| e.to_string())?;
    wrote.map_err(|e| e.to_string())?;
    if !result.status.success() { return Err(result.status.to_string()); }
    Ok(words(&String::from_utf8_lossy(&result.stdout), width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_system_language_and_saved_language_tags_pick_installed_packs() {
        for (tag, pack) in [("ru-RU", "rus"), ("tr", "tur"), ("uk_UA", "ukr"), ("zh-Hant", "chi_tra"),
            ("zh-CN", "chi_sim"), ("chi_sim", "chi_sim"), ("rus", "rus")] {
            assert_eq!(language_code(tag), pack);
        }
    }

    #[test]
    fn text_and_pdf_keep_the_line_breaks_and_word_positions() {
        let tsv = "5\t1\t1\t1\t1\t1\t3\t5\t16\t12\t95\tTwo\n\
                   5\t1\t1\t1\t1\t2\t24\t5\t24\t12\t98\twords\n\
                   5\t1\t2\t1\t1\t1\t3\t21\t25\t12\t91\tmore\n\
                   5\t1\t2\t1\t1\t2\t110\t21\t25\t12\t91\toutside";
        let result = words(tsv, 100, 50);
        assert_eq!(result.text, "Two words\r\nmore");
        assert_eq!(result.words.len(), 3);
        assert_eq!(result.words[2].y, 21.);
    }
}

//! Small PDFs for tests.
#![allow(dead_code)]

/// A page of paper for each text, in letters 24 points high.
pub fn pdf(pages: &[&str]) -> Vec<u8> {
    let pages: Vec<_> = pages.iter().map(|text| content(text)).collect();
    let pages: Vec<_> = pages.iter().map(String::as_str).collect();
    with_content(&pages)
}

fn content(text: &str) -> String {
    let mut content = "BT /F 24 Tf 30 TL 60 760 Td\n".to_owned();
    for line in text.lines() {
        let line = line.replace('\\', "\\\\");
        let line = line.replace('(', "\\(").replace(')', "\\)");
        content.push_str(&format!("({line}) Tj T*\n"));
    }
    content + "ET"
}

pub fn with_content(pages: &[&str]) -> Vec<u8> {
    let sized: Vec<_> = pages.iter().map(|page| (595, 842, *page)).collect();
    with_sizes(&sized)
}

pub fn with_sizes(pages: &[(u32, u32, &str)]) -> Vec<u8> {
    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", 4 + i * 2))
        .collect();
    let mut parts = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
    ];
    for (i, (wide, high, content)) in pages.iter().enumerate() {
        parts.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {wide} {high}] /Contents {} 0 R \
             /Resources << /Font << /F 3 0 R >> >> >>",
            5 + i * 2
        ));
        parts.push(format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ));
    }
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut places = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        places.push(out.len());
        out.extend(format!("{} 0 obj\n{part}\nendobj\n", i + 1).into_bytes());
    }
    let table = out.len();
    let count = parts.len() + 1;
    out.extend(format!("xref\n0 {count}\n0000000000 65535 f \n").into_bytes());
    for place in places {
        out.extend(format!("{place:010} 00000 n \n").into_bytes());
    }
    let end = format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n");
    out.extend(end.into_bytes());
    out
}

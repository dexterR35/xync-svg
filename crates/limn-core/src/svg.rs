//! The model's text -> the SVG file.
//!
//! - `extract`: Baidu's rule (the first `<svg ...>...</svg>`, and it must parse as XML).
//! - `crop_to_image`: the model always writes `width="1024" height="1024" viewBox="0 0 1024 1024"`
//!   over the whole padded 2048 square, at half scale, and leaves the grey bars empty
//!   (docs/LEARNINGS.md). Setting the viewBox to the image's own area and width/height to the
//!   image's size is exact: no path is touched.
//! - `safety`: an SVG is a document that can carry code. The window never inserts the model's
//!   markup as is (D10); the report names anything active or external.

use anyhow::{Result, bail};

/// Baidu's extraction: the first `<svg ...>...</svg>` that parses as XML.
pub fn extract(raw: &str) -> Result<String> {
    let Some(start) = find_svg_start(raw) else { bail!("incomplete SVG: no <svg> element") };
    let Some(end_rel) = raw[start..].find("</svg>") else { bail!("incomplete SVG: no </svg>") };
    let svg = &raw[start..start + end_rel + "</svg>".len()];
    if let Err(e) = roxmltree::Document::parse_with_options(svg, parse_options()) {
        bail!("invalid XML: {e}");
    }
    Ok(svg.to_string())
}

fn parse_options<'a>() -> roxmltree::ParsingOptions<'a> {
    roxmltree::ParsingOptions { allow_dtd: false, ..Default::default() }
}

fn find_svg_start(raw: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = raw[from..].find("<svg") {
        let at = from + i;
        let next = raw[at + 4..].chars().next();
        if matches!(next, Some(c) if c.is_whitespace() || c == '>' || c == '/') {
            return Some(at);
        }
        from = at + 4;
    }
    None
}

fn fmt_num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.to_string() }
}

/// Replace one attribute's value in the root `<svg ...>` tag (or add it).
fn set_root_attr(svg: &str, name: &str, value: &str) -> String {
    let tag_end = svg.find('>').unwrap_or(svg.len());
    let (head, tail) = svg.split_at(tag_end);
    let needle = format!(" {name}=\"");
    if let Some(i) = head.find(&needle) {
        let vstart = i + needle.len();
        if let Some(vlen) = head[vstart..].find('"') {
            return format!("{}{}{}{}", &head[..vstart], value, &head[vstart + vlen..], tail);
        }
    }
    let insert_at = if head.ends_with('/') { head.len() - 1 } else { head.len() };
    format!("{} {name}=\"{value}\"{}{}", &head[..insert_at], &head[insert_at..], tail)
}

/// The viewBox of the model's canvas (`0 0 1024 1024` in every output seen so far).
fn root_viewbox(svg: &str) -> Option<[f64; 4]> {
    let doc = roxmltree::Document::parse_with_options(svg, parse_options()).ok()?;
    let vb = doc.root_element().attribute("viewBox")?;
    let v: Vec<f64> = vb.split(|c: char| c.is_whitespace() || c == ',').filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
    (v.len() == 4).then(|| [v[0], v[1], v[2], v[3]])
}

/// Crop the canvas to the image's own area. `placed` is the image's box inside the 2048 square
/// (`prepare::Prepared::placed`); `source` its size, used for width/height.
pub fn crop_to_image(svg: &str, placed: (u32, u32, u32, u32), source: (u32, u32), square: u32) -> String {
    let Some([vx, vy, vw, vh]) = root_viewbox(svg) else { return svg.to_string() };
    let (sx, sy) = (vw / square as f64, vh / square as f64);
    let (x, y, w, h) = placed;
    let vb = format!(
        "{} {} {} {}",
        fmt_num(vx + x as f64 * sx),
        fmt_num(vy + y as f64 * sy),
        fmt_num(w as f64 * sx),
        fmt_num(h as f64 * sy)
    );
    let out = set_root_attr(svg, "viewBox", &vb);
    let out = set_root_attr(&out, "width", &source.0.to_string());
    set_root_attr(&out, "height", &source.1.to_string())
}

/// Elements and attributes that make an SVG active or reach outside it.
pub fn safety(svg: &str) -> Vec<String> {
    let mut found = Vec::new();
    let Ok(doc) = roxmltree::Document::parse_with_options(svg, parse_options()) else { return found };
    for node in doc.descendants().filter(|n| n.is_element()) {
        let tag = node.tag_name().name();
        if matches!(tag, "script" | "foreignObject" | "iframe" | "embed" | "object" | "audio" | "video") {
            found.push(format!("<{tag}> element"));
        }
        for a in node.attributes() {
            let name = a.name();
            let value = a.value().trim();
            if name.starts_with("on") {
                found.push(format!("event handler {name} on <{tag}>"));
            }
            if name == "href" && !value.starts_with('#') && !value.starts_with("data:image/") {
                found.push(format!("external link {value:?} on <{tag}>"));
            }
            if value.contains("url(") && !value.contains("url(#") {
                found.push(format!("external url() in {name} on <{tag}>"));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Element count and the text labels the model read (`data-ocr`), for the report.
pub fn stats(svg: &str) -> (usize, usize, usize) {
    let Ok(doc) = roxmltree::Document::parse_with_options(svg, parse_options()) else { return (0, 0, 0) };
    let elements = doc.descendants().filter(|n| n.is_element()).count();
    let groups = doc.descendants().filter(|n| n.has_tag_name("g")).count();
    let texts = doc.descendants().filter(|n| n.has_tag_name("text")).count();
    (elements, groups, texts)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHART: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1024\" height=\"1024\" viewBox=\"0 0 1024 1024\">\n  <path fill=\"#fff\" d=\"M0 171H1024V853H0Z\"/>\n</svg>";

    #[test]
    fn extract_takes_the_first_complete_svg() {
        let raw = format!("noise {CHART} trailing");
        assert_eq!(extract(&raw).unwrap(), CHART);
        assert!(extract("<svg width=\"1\">").is_err());
        assert!(extract("<svgx></svgx>").is_err());
    }

    #[test]
    fn crop_sets_the_image_area() {
        // chart.png 1200x800 placed at (0, 342, 2048, 1365) in the 2048 square
        let out = crop_to_image(CHART, (0, 342, 2048, 1365), (1200, 800), 2048);
        assert!(out.contains("viewBox=\"0 171 1024 682.5\""), "{out}");
        assert!(out.contains("width=\"1200\"") && out.contains("height=\"800\""), "{out}");
        assert!(out.contains("d=\"M0 171H1024V853H0Z\""));
    }

    #[test]
    fn safety_names_active_content() {
        let bad = "<svg xmlns=\"http://www.w3.org/2000/svg\"><script>x</script><rect onclick=\"y\"/><image href=\"http://e/x.png\"/><use href=\"#a\"/></svg>";
        let found = safety(bad);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(safety(CHART).is_empty());
    }
}

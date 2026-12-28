//! Original Taba toolbar glyphs. Solid fills avoid hinting issues at fractional DPI.
use gpui::{App, RenderImage};
use std::sync::Arc;
const DRAWINGS: [&str; 12] = [
    r##"<path fill="#b66b13" d="M3 6h15l5 5h6v17H3z"/><path fill="#f3b94c" d="M2 10h28l-2 17H4z"/><path fill="#ffe098" d="M2 10l4-6h9l3 6z"/><circle cx="22" cy="21" r="10" fill="#138254"/><path stroke="white" stroke-width="3" d="M22 15v12m-6-6h12"/>"##,
    r##"<path fill="#bc731b" d="M2 11h25v16H2z"/><path fill="#f7c356" d="M1 13h12l3 3h15l-4 13H4z"/><path fill="#1567bc" stroke="white" stroke-width="1.2" d="M12 2h8v9h6L16 22 6 11h6z"/>"##,
    r##"<path fill="#45728f" d="M5 4h22v26H5z"/><path fill="#e0f2fa" d="M8 7h16v20H8z"/><path fill="#25546f" d="M11 2h10v7H11z"/><path fill="none" stroke="#078253" stroke-linecap="round" stroke-width="3.7" d="M10 18l5 5L26 12"/>"##,
    r##"<path fill="#3a639e" d="M5 2h15l7 7v21H5z"/><path fill="#ebf6ff" d="M7 4h11v8h7v16H7z"/><path fill="#689acf" d="M18 3v9h9z"/><path stroke="#216dad" stroke-width="2" d="M10 16h12m-12 4h12m-12 4h8"/>"##,
    r##"<path fill="#ae3f39" d="M6 9h20l-2 20H8z"/><path fill="#e4594c" d="M8 10h16l-2 17H10zM4 5h24v4H4zM12 2h8v3h-8z"/><path stroke="#ffe4df" stroke-width="2" d="M13 13v11m6-11v11"/>"##,
    r##"<path fill="none" stroke="#284d72" stroke-width="6" stroke-linecap="round" d="M19 19l9 9"/><circle cx="13" cy="13" r="10.5" stroke="#147f90" stroke-width="3" fill="#c2edf0"/><path stroke="white" stroke-linecap="round" stroke-width="3" d="M7 13q1-6 6-6"/>"##,
    r##"<circle cx="16" cy="16" r="14" fill="#256fc0"/><circle cx="16" cy="9" r="2.2" fill="white"/><path stroke="white" stroke-width="3.3" d="M13 15h3v10m-4 0h9"/>"##,
    // Small list glyphs: parent, folder, document, archive and protected file.
    r##"<path fill="#d9982c" d="M2 7h10l4 4h14v17H2z"/><path fill="#ffca62" d="M2 13h28v15H2z"/><path fill="#2167ab" d="M19 2 9 14h7v10h6V14h7z"/>"##,
    r##"<path fill="#bb781c" d="M2 5h11l5 5h12v18H2z"/><path fill="#f4b53d" d="M3 6h10l5 5h11v16H3z"/><path fill="#ffda7b" d="M2 12h28v15H2z"/><path stroke="#ffecb3" stroke-width="2" d="M3 13h26"/>"##,
    r##"<path fill="#eff6ff" stroke="#6687a6" stroke-width="1.8" d="M6 2h13l7 7v21H6z"/><path fill="#85afcc" d="M18 2v9h8z"/><path stroke="#7295b6" stroke-width="2" d="M10 15h12m-12 5h12m-12 5h8"/>"##,
    r##"<path fill="#f4ba45" d="M2 5h12l4 4h12v18H2z"/><rect x="1" y="8" width="30" height="22" rx="3" fill="#185894"/><path stroke="#fff" stroke-width="4" d="M7 14h18m-9 0v12"/>"##,
    r##"<path fill="#f4f9ff" stroke="#708ea8" stroke-width="2" d="M5 2h14l6 7v19H5z"/><path fill="none" stroke="#80532e" stroke-width="3" d="M15 20v-4a5 5 0 0 1 10 0v4"/><rect fill="#eea637" x="10" y="18" width="20" height="13" rx="2"/><path stroke="#725225" stroke-width="3" d="M20 22v5"/>"##,
];
/// Prepare just the twelve static glyphs once. Keeping RenderImages avoids
/// the async placeholder frame and file-type lookups while scrolling.
pub fn icons(cx: &App) -> Vec<Arc<RenderImage>> {
    let renderer = cx.svg_renderer();
    DRAWINGS.iter().enumerate().map(|(i, drawing)| {
        let side = if i < 7 { 64 } else { 32 };
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{side}" height="{side}" viewBox="0 0 32 32">{drawing}</svg>"#
        );
        renderer.render_single_frame(svg.as_bytes(), 1.).expect("invalid built-in Taba glyph")
    }).collect()
}

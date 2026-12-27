//! Original backplates. Both inks use ordinary display-list path fills.
//! No stroke reaches beyond the padded text envelope, even on rotated labels.
use super::*;

pub(super) const PADDING: f32 = 4.0;

/// Keep composed symbols small and single-line. Never silently truncate a route name.
pub(super) fn over_limit(r: &LabelRequest) -> bool {
    r.shield.is_some() && (r.text.chars().nth(128).is_some() || r.text.contains(['\r', '\n']))
}

/// One straight shield per visible feature, centred on the longest visible run.
pub(super) fn on_line(runs: &[Vec<[f32; 2]>], extent: [f32; 4]) -> Vec<Vec<Position>> {
    let Some(run) = longest(runs) else {
        return vec![];
    };
    let [x, y] = midpoint(run);
    let centre = [
        x - (extent[0] + extent[2]) * 0.5,
        y - (extent[1] + extent[3]) * 0.5,
    ];
    vec![vec![turned(extent, centre, 0.0)]]
}

pub(super) fn draw(items: &mut Vec<Item>, r: &LabelRequest, p: &Position) {
    let Some(kind) = r.shield else { return };
    let Some([x0, y0, x1, y1]) = extent_of(r) else {
        return;
    };
    // A rotated straight text is carried by a two-point baseline through
    // the anchor. Keep the body and glyphs in that exact coordinate system.
    let ([x, y], sin, cos) = match p.path.as_deref() {
        Some([a, b]) => {
            let (sin, cos) = (b[1] - a[1]).atan2(b[0] - a[0]).sin_cos();
            ([(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5], sin, cos)
        }
        _ => (p.anchor, 0.0, 1.0),
    };
    let ink = match kind {
        LabelShield::Road => Color::rgb(29, 65, 117),
        LabelShield::Trail => Color::rgb(34, 86, 58),
        LabelShield::Callout => Color::rgb(68, 59, 43),
    };
    for (inset, color) in [(0., ink), (1., Color::WHITE)] {
        let (l, t, h, b) = (x0 + inset, y0 + inset, x1 - inset, y1 - inset);
        let centre = (l + h) * 0.5;
        let points = match kind {
            LabelShield::Road => vec![[l, t], [h, t], [h, b - 2.], [centre, b], [l, b - 2.]],
            LabelShield::Trail => vec![
                [l + 2., t],
                [h - 2., t],
                [h, t + 2.],
                [h, b - 2.],
                [h - 2., b],
                [l + 2., b],
                [l, b - 2.],
                [l, t + 2.],
            ],
            LabelShield::Callout => vec![
                [l, t],
                [h, t],
                [h, b - 2.],
                [centre + 2., b - 2.],
                [centre, b],
                [centre - 2., b - 2.],
                [l, b - 2.],
            ],
        };
        let points: Vec<_> = points
            .into_iter()
            .map(|[u, v]| [x + u * cos - v * sin, y + u * sin + v * cos])
            .collect();
        items.push(Item::Path(PathItem {
            path: Path::polygon(&points),
            fill: Some(color.into()),
            stroke: None,
            feature: Some(r.feature),
        }));
    }
}

//! How wide the panes of each view are, and moving the borders between them.

use ratatui::layout::Rect;

use super::View;

/// The narrowest a pane can be made, in columns.
const NARROWEST: u16 = 14;

/// Widths are kept in thousandths, so that they hold on any screen.
pub fn defaults(view: View) -> &'static [u16] {
    match view {
        View::Projects => &[200, 390, 410],
        View::Sessions => &[550, 450],
        View::Memory | View::Config | View::Files => &[380, 620],
        View::History => &[500, 500],
        View::Trash => &[450, 550],
        View::Cleanup => &[290, 350, 360],
        View::Stats => &[1000],
    }
}

/// The panes of a view, from left to right, for this width. Panes that do not
/// fit are dropped from the side away from the focus.
pub fn columns(body: Rect, weights: &[u16], focus: usize) -> Vec<(usize, Rect)> {
    let fit = if body.width >= 110 {
        3
    } else if body.width >= 64 {
        2
    } else {
        1
    };
    let count = weights.len().min(fit);
    let first = focus.saturating_sub(count - 1).min(weights.len() - count);
    let shown = first..first + count;
    let total: u32 = shown.clone().map(|i| u32::from(weights[i])).sum();
    let (mut before, mut x) = (0, body.x);
    shown
        .clone()
        .map(|i| {
            // Each border is placed from the running sum, so that moving one
            // leaves the others where they are.
            before += u32::from(weights[i]);
            let after = (shown.end - i - 1) as u16;
            let end = if after == 0 {
                body.right()
            } else {
                // Whatever the weights, no pane is squeezed to nothing.
                let end = body.x + (u32::from(body.width) * before / total) as u16;
                end.max(x + NARROWEST).min(body.right() - after * NARROWEST)
            };
            let area = Rect { x, width: end - x, ..body };
            x = end;
            (i, area)
        })
        .collect()
}

/// The weights that put the right border of pane `left` at column `at`, given
/// the panes on screen. Only the two panes beside that border change.
pub fn moved(weights: &[u16], shown: &[(usize, Rect)], left: usize, at: u16) -> Option<Vec<u16>> {
    let a = shown.iter().find(|(i, _)| *i == left)?.1;
    let b = shown.iter().find(|(i, _)| *i == left + 1)?.1;
    let both = a.width + b.width;
    let narrowest = NARROWEST.min(both / 2);
    let wide = (at.saturating_sub(a.x) + 1).clamp(narrowest, both - narrowest);

    let body: u32 = shown.iter().map(|(_, r)| u32::from(r.width)).sum();
    let total: u32 = shown.iter().map(|&(i, _)| u32::from(weights[i])).sum();
    let before: u32 = shown.iter().take_while(|&&(i, _)| i < left).map(|&(i, _)| u32::from(weights[i])).sum();
    let columns = u32::from(a.x - shown[0].1.x + wide);
    let pair = weights[left] + weights[left + 1];
    let new = (columns * total).div_ceil(body).saturating_sub(before).clamp(1, u32::from(pair) - 1) as u16;

    let mut out = weights.to_vec();
    out[left] = new;
    out[left + 1] = pair - new;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_border_goes_where_it_is_put_and_no_other_moves() {
        let body = Rect { x: 0, y: 1, width: 157, height: 40 };
        let weights = defaults(View::Projects);
        let shown = columns(body, weights, 0);
        for at in [20, 33, 61, 70] {
            let now = columns(body, &moved(weights, &shown, 0, at).unwrap(), 0);
            assert_eq!(now[0].1.right() - 1, at);
            assert_eq!(now[2], shown[2]);
        }
        // Neither pane beside the border is squeezed out of sight.
        let squeezed = columns(body, &moved(weights, &shown, 1, 0).unwrap(), 0);
        assert_eq!(squeezed[1].1.width, NARROWEST);
        for lopsided in [[1, 1000, 1], [1000, 1, 1], [1, 1, 1000]] {
            assert!(columns(body, &lopsided, 0).iter().all(|(_, area)| area.width >= NARROWEST), "{lopsided:?}");
        }
    }
}

//! Variable-height virtualization using prefix sums and binary search.
use std::ops::Range;

#[derive(Debug, Default)]
pub(crate) struct Heights(Vec<f32>);

#[derive(Debug, PartialEq)]
pub(crate) struct Visible {
    pub indices: Range<usize>,
    pub before: f32,
    pub after: f32,
}

impl Heights {
    pub fn rebuild(&mut self, rows: impl IntoIterator<Item = f32>) {
        self.0.clear();
        self.0.push(0.);
        let mut sum = 0.;
        for height in rows {
            sum += height.max(1.);
            self.0.push(sum);
        }
    }

    pub fn offset(&self, index: usize) -> f32 {
        self.0.get(index).copied().unwrap_or_else(|| self.total())
    }

    pub fn total(&self) -> f32 {
        self.0.last().copied().unwrap_or_default()
    }

    pub fn window(&self, offset: f32, height: f32, overscan: f32) -> Visible {
        let limit = self.0.len().saturating_sub(1);
        let first = self
            .0
            .partition_point(|&p| p <= (offset - overscan).max(0.))
            .saturating_sub(1)
            .min(limit);
        let last = self
            .0
            .partition_point(|&p| p < offset + height + overscan)
            .min(limit)
            .max(first);
        Visible {
            indices: first..last,
            before: self.offset(first),
            after: (self.total() - self.offset(last)).max(0.),
        }
    }
}

pub(crate) fn fixed_window(count: usize, offset: f32, height: f32, cell: f32) -> Visible {
    let first = (offset / cell).floor().max(0.) as usize;
    let end = ((offset + height) / cell).ceil().max(0.) as usize;
    let first = first.saturating_sub(2).min(count);
    let end = end.saturating_add(2).clamp(first, count);
    Visible {
        indices: first..end,
        before: first as f32 * cell,
        after: (count - end) as f32 * cell,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ten_thousand_rows_only_construct_visible_and_overscan() {
        let mut layout = Heights::default();
        layout.rebuild((0..10_000).map(|i| if i % 21 == 0 { 192. } else { 88. }));
        for offset in [0., 322_400., layout.total() - 900.] {
            let visible = layout.window(offset, 900., 240.);
            let built: Vec<_> = (0..10_000)
                .zip(0..)
                .skip(visible.indices.start)
                .take(visible.indices.len())
                .collect();
            assert!(built.len() < 18);
            assert!(visible.before + 900.0 + visible.after <= layout.total() + 900.);
        }
        let dialogs = fixed_window(10_000, 300_000., 900., 64.);
        assert!(dialogs.indices.len() <= 20);
        eprintln!(
            "10000 history and 10000 dialog rows each produced fewer than 20 cells per window"
        );
    }
}

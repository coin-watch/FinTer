//! Shared responsive sizing for chart overlays.
//!
//! The chart canvas already fills its module; these metrics keep the legends in
//! proportion with the available plot area instead of using fixed pixel sizes.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartMetrics {
    pub pane_width: f32,
    pub pane_height: f32,
    pub plot_width: f32,
    pub plot_height: f32,
    pub scale: f32,
    pub text_size: f32,
    pub legend_text_size: f32,
    pub compact: bool,
}

impl Default for ChartMetrics {
    fn default() -> Self {
        Self::new(800.0, 500.0, 740.0, 460.0)
    }
}

impl ChartMetrics {
    pub fn new(pane_width: f32, pane_height: f32, plot_width: f32, plot_height: f32) -> Self {
        let pane_width = if pane_width.is_finite() && pane_width > 0.0 {
            pane_width
        } else {
            800.0
        };
        let pane_height = if pane_height.is_finite() && pane_height > 0.0 {
            pane_height
        } else {
            500.0
        };
        let plot_width = if plot_width.is_finite() && plot_width > 0.0 {
            plot_width
        } else {
            (pane_width - 64.0).max(80.0)
        };
        let plot_height = if plot_height.is_finite() && plot_height > 0.0 {
            plot_height
        } else {
            pane_height.max(80.0)
        };

        let scale = ((pane_width / 1000.0).min(pane_height / 700.0)).clamp(0.75, 1.35);
        // Chart content matches the pane title bar's 12 px controls at typical
        // sizes and grows only modestly on large panes. It must not shrink
        // below the title bar when the pane gets smaller.
        const TITLE_BAR_TEXT_SIZE: f32 = 12.0;
        const MAX_OVERLAY_TEXT_SIZE: f32 = 14.0;
        let text_size = (12.0 * scale).clamp(TITLE_BAR_TEXT_SIZE, MAX_OVERLAY_TEXT_SIZE);
        let legend_text_size = (12.5 * scale).clamp(TITLE_BAR_TEXT_SIZE, MAX_OVERLAY_TEXT_SIZE);

        Self {
            pane_width,
            pane_height,
            plot_width,
            plot_height,
            scale,
            text_size,
            legend_text_size,
            compact: pane_width < 520.0 || pane_height < 220.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_panes_reduce_overlay_density() {
        let small = ChartMetrics::new(320.0, 180.0, 260.0, 130.0);
        let large = ChartMetrics::new(1600.0, 900.0, 1500.0, 760.0);
        assert!(small.compact);
        assert!(small.text_size <= large.text_size);
        assert!(small.legend_text_size <= large.legend_text_size);
    }

    #[test]
    fn chart_text_keeps_title_bar_floor() {
        for (pane_width, pane_height) in [
            (320.0, 180.0),
            (640.0, 360.0),
            (800.0, 500.0),
            (1200.0, 800.0),
            (1600.0, 900.0),
        ] {
            let metrics = ChartMetrics::new(pane_width, pane_height, 0.0, 0.0);
            assert!(
                metrics.text_size >= 12.0,
                "text_size {} below title-bar size at {pane_width}x{pane_height}",
                metrics.text_size
            );
            assert!(metrics.legend_text_size >= 12.0);
            assert!(metrics.text_size <= 14.0);
            assert!(metrics.legend_text_size <= 14.0);
            assert!(metrics.legend_text_size >= metrics.text_size);
        }

        let default = ChartMetrics::default();
        assert_eq!(default.text_size, 12.0);
        assert_eq!(default.legend_text_size, 12.0);

        let large = ChartMetrics::new(1600.0, 900.0, 1500.0, 760.0);
        assert_eq!(large.text_size, 14.0);
        assert_eq!(large.legend_text_size, 14.0);
    }

    #[test]
    fn invalid_plot_size_falls_back_to_pane_size() {
        let metrics = ChartMetrics::new(900.0, 500.0, 0.0, 0.0);
        assert!(metrics.plot_width > 0.0);
        assert!(metrics.plot_height > 0.0);
        assert!(!metrics.compact);
    }

    #[test]
    fn fallback_plot_height_does_not_reserve_toolbar_space() {
        let metrics = ChartMetrics::new(900.0, 500.0, 0.0, 0.0);
        assert_eq!(metrics.plot_height, 500.0);
    }
}

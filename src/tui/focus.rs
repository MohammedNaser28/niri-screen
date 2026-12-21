/// Visual pane a [`Focus`] target belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Outputs,
    Layout,
    Settings,
}

/// Keyboard/mouse focus. Apply is three targets so Live/Save/Both are
/// first-class, not a hidden chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Outputs,
    Layout,
    Resolution,
    Refresh,
    Scale,
    Position,
    Transform,
    Enable,
    ApplyLive,
    ApplySave,
    ApplyBoth,
}

impl Focus {
    pub const ALL: [Focus; 11] = [
        Focus::Outputs,
        Focus::Layout,
        Focus::Resolution,
        Focus::Refresh,
        Focus::Scale,
        Focus::Position,
        Focus::Transform,
        Focus::Enable,
        Focus::ApplyLive,
        Focus::ApplySave,
        Focus::ApplyBoth,
    ];

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let i = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Self::ALL[(i + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// The pane this target highlights: Outputs -> Displays,
    /// Layout -> Layout, every field/apply target -> Settings.
    pub fn pane(self) -> Pane {
        match self {
            Focus::Outputs => Pane::Outputs,
            Focus::Layout => Pane::Layout,
            _ => Pane::Settings,
        }
    }

    pub fn is_apply(self) -> bool {
        matches!(self, Focus::ApplyLive | Focus::ApplySave | Focus::ApplyBoth)
    }

    /// Move one row down inside `Pane::Settings` (`Resolution` -> ... ->
    /// `Enable` -> `ApplyLive`). Clamps on the Apply row; non-Settings
    /// targets are returned unchanged.
    pub fn settings_down(self) -> Self {
        match self {
            Focus::Resolution => Focus::Refresh,
            Focus::Refresh => Focus::Scale,
            Focus::Scale => Focus::Position,
            Focus::Position => Focus::Transform,
            Focus::Transform => Focus::Enable,
            Focus::Enable => Focus::ApplyLive,
            other => other,
        }
    }

    /// Move one row up inside `Pane::Settings`. From any Apply button this
    /// returns to `Enable`; clamps on `Resolution`; non-Settings targets are
    /// returned unchanged.
    pub fn settings_up(self) -> Self {
        match self {
            Focus::Refresh => Focus::Resolution,
            Focus::Scale => Focus::Refresh,
            Focus::Position => Focus::Scale,
            Focus::Transform => Focus::Position,
            Focus::Enable => Focus::Transform,
            Focus::ApplyLive | Focus::ApplySave | Focus::ApplyBoth => Focus::Enable,
            other => other,
        }
    }

    /// Step horizontally across the three Apply buttons (`Live`, `Save`,
    /// `Both`), wrapping within the Apply row. Non-Apply targets are
    /// returned unchanged.
    pub fn apply_step(self, dir: i32) -> Self {
        const APPLY: [Focus; 3] = [Focus::ApplyLive, Focus::ApplySave, Focus::ApplyBoth];
        let Some(idx) = APPLY.iter().position(|f| *f == self) else {
            return self;
        };
        let next = (idx as i32 + dir).rem_euclid(APPLY.len() as i32) as usize;
        APPLY[next]
    }

    /// Short human-readable name for the footer focus readout.
    pub fn name(self) -> &'static str {
        match self {
            Focus::Outputs => "Outputs",
            Focus::Layout => "Layout",
            Focus::Resolution => "Resolution",
            Focus::Refresh => "Refresh",
            Focus::Scale => "Scale",
            Focus::Position => "Position",
            Focus::Transform => "Transform",
            Focus::Enable => "Enabled",
            Focus::ApplyLive => "Apply: Live",
            Focus::ApplySave => "Apply: Save",
            Focus::ApplyBoth => "Apply: Both",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn tab_backtab_cycle_pane_mapping_and_names() {
        let expected_panes = [
            (Focus::Outputs, Pane::Outputs),
            (Focus::Layout, Pane::Layout),
            (Focus::Resolution, Pane::Settings),
            (Focus::Refresh, Pane::Settings),
            (Focus::Scale, Pane::Settings),
            (Focus::Position, Pane::Settings),
            (Focus::Transform, Pane::Settings),
            (Focus::Enable, Pane::Settings),
            (Focus::ApplyLive, Pane::Settings),
            (Focus::ApplySave, Pane::Settings),
            (Focus::ApplyBoth, Pane::Settings),
        ];
        assert_eq!(expected_panes.len(), Focus::ALL.len());

        let mut cur = Focus::Outputs;
        let mut seen = Vec::new();
        let mut names = HashSet::new();
        for &(target, pane) in &expected_panes {
            assert_eq!(cur, target);
            assert_eq!(target.pane(), pane, "{target:?}");
            assert_eq!(target.next().prev(), target, "{target:?}");
            assert_eq!(target.prev().next(), target, "{target:?}");
            assert!(!target.name().is_empty(), "{target:?}");
            assert!(names.insert(target.name()), "duplicate name for {target:?}");
            seen.push(cur);
            cur = cur.next();
        }
        assert_eq!(cur, Focus::Outputs);
        assert_eq!(seen.as_slice(), &Focus::ALL);
    }

    #[test]
    fn settings_vertical_and_apply_horizontal_navigation() {
        let down_cases = [
            (Focus::Resolution, Focus::Refresh),
            (Focus::Refresh, Focus::Scale),
            (Focus::Scale, Focus::Position),
            (Focus::Position, Focus::Transform),
            (Focus::Transform, Focus::Enable),
            (Focus::Enable, Focus::ApplyLive),
            (Focus::ApplyLive, Focus::ApplyLive),
            (Focus::Outputs, Focus::Outputs),
        ];
        for (from, want) in down_cases {
            assert_eq!(from.settings_down(), want, "down from {from:?}");
        }

        let up_cases = [
            (Focus::Resolution, Focus::Resolution),
            (Focus::Refresh, Focus::Resolution),
            (Focus::Scale, Focus::Refresh),
            (Focus::Position, Focus::Scale),
            (Focus::Transform, Focus::Position),
            (Focus::Enable, Focus::Transform),
            (Focus::ApplyLive, Focus::Enable),
            (Focus::ApplySave, Focus::Enable),
            (Focus::ApplyBoth, Focus::Enable),
            (Focus::Layout, Focus::Layout),
        ];
        for (from, want) in up_cases {
            assert_eq!(from.settings_up(), want, "up from {from:?}");
        }

        let apply_cases = [
            (Focus::ApplyLive, 1, Focus::ApplySave),
            (Focus::ApplySave, 1, Focus::ApplyBoth),
            (Focus::ApplyBoth, 1, Focus::ApplyLive),
            (Focus::ApplyLive, -1, Focus::ApplyBoth),
            (Focus::Scale, 1, Focus::Scale),
        ];
        for (from, dir, want) in apply_cases {
            assert_eq!(
                from.apply_step(dir),
                want,
                "apply_step({dir}) from {from:?}"
            );
        }
    }
}

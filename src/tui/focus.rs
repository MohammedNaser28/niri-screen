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

    pub fn is_apply(self) -> bool {
        matches!(self, Focus::ApplyLive | Focus::ApplySave | Focus::ApplyBoth)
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

    #[test]
    fn tab_cycle_visits_every_target_once() {
        let mut f = Focus::Outputs;
        let mut seen = Vec::new();
        for _ in 0..Focus::ALL.len() {
            seen.push(f);
            f = f.next();
        }
        assert_eq!(f, Focus::Outputs);
        assert_eq!(seen.len(), Focus::ALL.len());
        for item in Focus::ALL {
            assert!(seen.contains(&item), "missing {item:?}");
        }
    }

    #[test]
    fn backtab_is_inverse_of_tab() {
        for f in Focus::ALL {
            assert_eq!(f.next().prev(), f);
            assert_eq!(f.prev().next(), f);
        }
    }

    #[test]
    fn every_focus_has_a_distinct_readout_name() {
        use std::collections::HashSet;
        let names: HashSet<_> = Focus::ALL.iter().map(|f| f.name()).collect();
        assert_eq!(names.len(), Focus::ALL.len());
        assert!(names.iter().all(|n| !n.is_empty()));
    }
}

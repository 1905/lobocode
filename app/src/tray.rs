use crate::types::PanelState;
#[derive(Clone, PartialEq)]
pub struct Look {
    phase: String,
    progress: u8,
    title: String,
}
pub fn look(s: &PanelState) -> Look {
    Look {
        phase: s.phase.word().into(),
        progress: (s.boot_progress * 50.0).round().clamp(0.0, 50.0) as u8,
        title: s.menu_text.clone(),
    }
}
pub fn changes(prev: Option<&Look>, next: &Look) -> (bool, bool) {
    (
        prev.is_none_or(|p| p.phase != next.phase || p.progress != next.progress),
        prev.is_none_or(|p| p.title != next.title),
    )
}
#[cfg(test)]
mod tests {
    #[test]
    fn unchanged_tray_is_not_redrawn() {
        let s = crate::types::PanelState::default();
        let a = super::look(&s);
        assert_eq!(super::changes(None, &a), (true, true));
        assert_eq!(super::changes(Some(&a), &a), (false, false));
        let mut b = a.clone();
        b.title = "off".into();
        assert_eq!(super::changes(Some(&a), &b), (false, true));
    }
}

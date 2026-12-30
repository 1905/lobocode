use crate::types::Note;
pub trait Notifier: Send + Sync {
    fn send(&self, n: &Note);
}
pub fn bundled() -> bool {
    std::env::current_exe().ok().is_some_and(|p| {
        p.ancestors()
            .any(|p| p.extension().is_some_and(|s| s == "app"))
    })
}

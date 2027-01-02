use parking_lot::Mutex;

static CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);

thread_local! {
    /// The in-memory clipboard of the headless app on this thread, if it runs one: `Some`
    /// holding its contents, which the platform clipboard never sees.
    static IN_MEMORY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Gives this thread an empty in-memory clipboard until dropped.
pub(crate) struct InMemoryClipboard(());

impl InMemoryClipboard {
    pub(crate) fn install() -> Self {
        IN_MEMORY.with(|clipboard| *clipboard.borrow_mut() = Some(String::new()));
        Self(())
    }
}

impl Drop for InMemoryClipboard {
    fn drop(&mut self) {
        let _ = IN_MEMORY.try_with(|clipboard| *clipboard.borrow_mut() = None);
    }
}

pub struct Clipboard {
    clipboard: arboard::Clipboard,
}

#[derive(Clone, Debug)]
pub enum ClipboardError {
    NotAvailable,
    ProviderError(String),
    PathError(String),
}

impl Clipboard {
    pub fn get_contents() -> Result<String, ClipboardError> {
        if let Some(contents) = IN_MEMORY.with(|clipboard| clipboard.borrow().clone()) {
            return Ok(contents);
        }
        CLIPBOARD
            .lock()
            .as_mut()
            .ok_or(ClipboardError::NotAvailable)?
            .clipboard
            .get_text()
            .map_err(|e| ClipboardError::ProviderError(e.to_string()))
    }

    pub fn set_contents(s: String) -> Result<(), ClipboardError> {
        if s.is_empty() {
            return Err(ClipboardError::ProviderError(
                "content is empty".to_string(),
            ));
        }
        let in_memory = IN_MEMORY.with(|clipboard| {
            clipboard
                .borrow_mut()
                .as_mut()
                .map(|contents| *contents = s.clone())
                .is_some()
        });
        if in_memory {
            return Ok(());
        }
        CLIPBOARD
            .lock()
            .as_mut()
            .ok_or(ClipboardError::NotAvailable)?
            .clipboard
            .set_text(s)
            .map_err(|e| ClipboardError::ProviderError(e.to_string()))
    }

    #[cfg(windows)]
    pub fn get_file_list() -> Result<Vec<std::path::PathBuf>, ClipboardError> {
        if IN_MEMORY.with(|clipboard| clipboard.borrow().is_some()) {
            return Ok(Vec::new());
        }
        let mut out: Vec<String> = Vec::new();
        clipboard_win::raw::get_file_list(&mut out)
            .map_err(|e| ClipboardError::ProviderError(e.to_string()))?;
        Ok(out.into_iter().map(std::path::PathBuf::from).collect())
    }

    /// Without a clipboard the app runs all the same, and copying says that there is none.
    pub(crate) fn init() {
        let mut clipboard = CLIPBOARD.lock();
        if clipboard.is_none() {
            *clipboard = arboard::Clipboard::new()
                .ok()
                .map(|clipboard| Self { clipboard });
        }
    }
}

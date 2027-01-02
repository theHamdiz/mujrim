//! The window of the system in which a file is given to another program or person. macOS and
//! Windows have one. Other systems have none, so nothing is offered there.

use std::path::Path;

/// Whether this system can show the window.
pub const EXISTS: bool = cfg!(any(target_os = "macos", windows));

/// Shows the window for a file. To be called by the thread of the window.
#[cfg(target_os = "macos")]
pub fn open(path: &Path) -> Result<(), String> {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSSharingServicePicker};
    use objc2_foundation::{NSArray, NSRect, NSRectEdge, NSSize, NSString, NSURL};

    let thread = MainThreadMarker::new().ok_or("Sharing has to begin in the window.")?;
    let window = NSApplication::sharedApplication(thread).keyWindow();
    let view = window
        .and_then(|window| window.contentView())
        .ok_or("There is no window to share from.")?;
    let file = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let file: Retained<AnyObject> = Retained::into_super(Retained::into_super(file));
    let items = NSArray::from_retained_slice(&[file]);
    // SAFETY: the picker takes file addresses, and nothing else is in the list.
    let picker =
        unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
    let size = view.bounds().size;
    let middle = NSRect::new(
        objc2_foundation::NSPoint::new(size.width / 2.0, size.height / 2.0),
        NSSize::new(1.0, 1.0),
    );
    picker.showRelativeToRect_ofView_preferredEdge(middle, &view, NSRectEdge::MinY);
    Ok(())
}

/// Shows the window for a file. To be called by the thread of the window.
#[cfg(windows)]
pub fn open(path: &Path) -> Result<(), String> {
    share(path).map_err(|error| format!("Windows could not share it: {}", error.message()))
}

#[cfg(windows)]
fn share(path: &Path) -> windows::core::Result<()> {
    use windows::ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager};
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::{IStorageItem, StorageFile};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows::Win32::UI::Shell::IDataTransferManagerInterop;
    use windows::core::{AgileReference, HSTRING, Interface, Ref, factory};

    thread_local! {
        static ASKED: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
    }
    let name = HSTRING::from(path.file_name().unwrap_or_default());
    let path = HSTRING::from(path);
    // The thread of the window may not wait for this.
    let find = move || AgileReference::new(&StorageFile::GetFileFromPathAsync(&path)?.join()?);
    let file = std::thread::spawn(find)
        .join()
        .unwrap_or_else(|_| Err(windows::core::Error::empty()))?;
    // SAFETY: the window belongs to this thread and is open while the person presses a button
    // in it.
    let (window, interop) = unsafe {
        (
            GetActiveWindow(),
            factory::<DataTransferManager, IDataTransferManagerInterop>()?,
        )
    };
    // SAFETY: as above.
    let manager: DataTransferManager = unsafe { interop.GetForWindow(window)? };
    let asked = TypedEventHandler::new(
        move |_: Ref<'_, DataTransferManager>, event: Ref<'_, DataRequestedEventArgs>| {
            let data = event.ok()?.Request()?.Data()?;
            data.Properties()?.SetTitle(&name)?;
            let items = vec![Some(file.resolve()?.cast::<IStorageItem>()?)];
            let items = windows_collections::IIterable::from(items);
            data.SetStorageItemsReadOnly(&items)
        },
    );
    // The answer for the file before this one would be given as well.
    if let Some(before) = ASKED.take() {
        manager.RemoveDataRequested(before)?;
    }
    ASKED.set(Some(manager.DataRequested(&asked)?));
    // SAFETY: as above.
    unsafe { interop.ShowShareUIForWindow(window) }
}

/// This system has no such window.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn open(_: &Path) -> Result<(), String> {
    Err("This system has no window for sharing. Copy or save the file.".to_owned())
}

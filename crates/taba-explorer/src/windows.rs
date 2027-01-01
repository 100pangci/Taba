use crate::{Action, protocol};
use std::{
    ffi::c_void,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    ptr, slice,
    sync::atomic::{AtomicUsize, Ordering},
};
use windows::{
    Win32::{
        Foundation::{
            CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOTIMPL,
            E_OUTOFMEMORY, E_POINTER, E_UNEXPECTED, HMODULE, S_FALSE, S_OK,
        },
        Globalization::GetUserDefaultUILanguage,
        System::{
            Com::{CoTaskMemAlloc, CoTaskMemFree, IClassFactory, IClassFactory_Impl},
            LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW},
        },
        UI::Shell::{
            ECF_DEFAULT, ECS_ENABLED, IEnumExplorerCommand, IExplorerCommand,
            IExplorerCommand_Impl, IShellItem, IShellItemArray, SIGDN_FILESYSPATH,
        },
    },
    core::{BOOL, GUID, HRESULT, IUnknown, Interface, PWSTR, Ref, implement},
};

static OBJECTS: AtomicUsize = AtomicUsize::new(0);
static SERVER_LOCKS: AtomicUsize = AtomicUsize::new(0);

struct ActiveObject;

impl ActiveObject {
    fn new() -> windows::core::Result<Self> {
        OBJECTS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                count.checked_add(1)
            })
            .map(|_| Self)
            .map_err(|_| E_UNEXPECTED.into())
    }
}

impl Drop for ActiveObject {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::AcqRel);
    }
}

fn adjust_server_locks(lock: bool) -> windows::core::Result<()> {
    SERVER_LOCKS
        .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
            if lock {
                count.checked_add(1)
            } else {
                count.checked_sub(1)
            }
        })
        .map(|_| ())
        .map_err(|_| E_UNEXPECTED.into())
}

#[implement(IExplorerCommand)]
struct ExplorerCommand {
    action: Action,
    _active: ActiveObject,
}

impl ExplorerCommand {
    fn title(&self) -> &'static str {
        current_title(self.action)
    }
}

fn current_title(action: Action) -> &'static str {
    action.title_for_language(unsafe { GetUserDefaultUILanguage() })
}

#[allow(non_snake_case)]
impl IExplorerCommand_Impl for ExplorerCommand_Impl {
    fn GetTitle(&self, _: Ref<IShellItemArray>) -> windows::core::Result<PWSTR> {
        allocate_wide(self.title())
    }

    fn GetIcon(&self, _: Ref<IShellItemArray>) -> windows::core::Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetToolTip(&self, _: Ref<IShellItemArray>) -> windows::core::Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> windows::core::Result<GUID> {
        Ok(GUID::from_u128(self.action.clsid()))
    }

    fn GetState(&self, _: Ref<IShellItemArray>, _: BOOL) -> windows::core::Result<u32> {
        Ok(ECS_ENABLED.0 as u32)
    }

    fn Invoke(
        &self,
        items: Ref<IShellItemArray>,
        _: Ref<windows::Win32::System::Com::IBindCtx>,
    ) -> windows::core::Result<()> {
        let paths = selected_paths(items)?;
        launch_taba(self.action, paths)
    }

    fn GetFlags(&self) -> windows::core::Result<u32> {
        Ok(ECF_DEFAULT.0 as u32)
    }

    fn EnumSubCommands(&self) -> windows::core::Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(IClassFactory)]
struct ClassFactory {
    action: Action,
    _active: ActiveObject,
}

#[allow(non_snake_case)]
impl IClassFactory_Impl for ClassFactory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        interface_id: *const GUID,
        output: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        if output.is_null() || interface_id.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            output.write(ptr::null_mut());
        }
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let command: IExplorerCommand = ExplorerCommand {
            action: self.action,
            _active: ActiveObject::new()?,
        }
        .into();
        query_interface(&command, interface_id, output)
    }

    fn LockServer(&self, lock: BOOL) -> windows::core::Result<()> {
        adjust_server_locks(lock.0 != 0)
    }
}

fn allocate_wide(value: &str) -> windows::core::Result<PWSTR> {
    let mut wide = value.encode_utf16().collect::<Vec<_>>();
    wide.push(0);
    let byte_length = wide
        .len()
        .checked_mul(size_of::<u16>())
        .ok_or(E_OUTOFMEMORY)?;
    let output = unsafe { CoTaskMemAlloc(byte_length).cast::<u16>() };
    if output.is_null() {
        return Err(E_OUTOFMEMORY.into());
    }
    unsafe {
        ptr::copy_nonoverlapping(wide.as_ptr(), output, wide.len());
    }
    Ok(PWSTR(output))
}

struct CoTaskWide(PWSTR);

impl Drop for CoTaskWide {
    fn drop(&mut self) {
        unsafe {
            CoTaskMemFree(Some(self.0.0.cast()));
        }
    }
}

fn shell_path(item: &IShellItem) -> windows::core::Result<String> {
    let allocated = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH)? };
    if allocated.0.is_null() {
        return Err(E_POINTER.into());
    }
    let allocated = CoTaskWide(allocated);
    let mut length = 0;
    while length <= protocol::MAX_PATH_BYTES && unsafe { *allocated.0.0.add(length) } != 0 {
        length += 1;
    }
    if length > protocol::MAX_PATH_BYTES {
        return Err(E_INVALIDARG.into());
    }
    let units = unsafe { slice::from_raw_parts(allocated.0.0, length) };
    protocol::path_from_utf16(units).map_err(|_| E_INVALIDARG.into())
}

fn selected_paths(items: Ref<IShellItemArray>) -> windows::core::Result<Vec<String>> {
    let array = items.ok()?;
    let count = unsafe { array.GetCount()? } as usize;
    if count == 0 || count > protocol::MAX_ITEMS {
        return Err(E_INVALIDARG.into());
    }

    let mut paths = Vec::with_capacity(count);
    let mut total = 12usize;
    for index in 0..count {
        let item = unsafe { array.GetItemAt(index as u32)? };
        let path = shell_path(&item)?;
        total = total
            .checked_add(4)
            .and_then(|size| size.checked_add(path.len()))
            .ok_or(E_INVALIDARG)?;
        if total > protocol::MAX_TOTAL_BYTES {
            return Err(E_INVALIDARG.into());
        }
        paths.push(path);
    }
    Ok(paths)
}

fn module_directory() -> windows::core::Result<PathBuf> {
    let mut module = HMODULE::default();
    let module_address = DllCanUnloadNow as *const () as *const u16;
    unsafe {
        GetModuleHandleExW(
            0x0000_0006,
            windows::core::PCWSTR(module_address),
            &mut module,
        )?;
    }
    let mut buffer = vec![0u16; 32_768];
    let length = unsafe { GetModuleFileNameW(Some(module), &mut buffer) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(E_FAIL.into());
    }
    buffer.truncate(length);
    let module_path = PathBuf::from(std::ffi::OsString::from_wide(&buffer));
    if !module_path.is_absolute() {
        return Err(E_FAIL.into());
    }
    module_path
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| E_FAIL.into())
}

fn launch_taba(action: Action, paths: Vec<String>) -> windows::core::Result<()> {
    let encoded = protocol::encode_paths(&paths).map_err(|_| E_INVALIDARG)?;
    let executable = module_directory()?.join("taba.exe");
    let metadata = std::fs::symlink_metadata(&executable).map_err(|_| E_FAIL)?;
    if !metadata.file_type().is_file() || !executable.is_absolute() {
        return Err(E_FAIL.into());
    }

    let mut child = Command::new(executable)
        .args(["--gui", "--action", action.key(), "--paths-stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|_| E_FAIL)?;
    let input = child.stdin.take().ok_or(E_FAIL)?;
    protocol::write_encoded_paths(input, &encoded)
        .map_err(|_| windows::core::Error::from(E_FAIL))?;
    drop(child);
    Ok(())
}

fn query_interface<T: Interface>(
    object: &T,
    interface_id: *const GUID,
    output: *mut *mut c_void,
) -> windows::core::Result<()> {
    if interface_id.is_null() || output.is_null() {
        return Err(E_POINTER.into());
    }
    unsafe {
        output.write(ptr::null_mut());
    }
    let unknown = object.cast::<IUnknown>()?;
    unsafe { (unknown.vtable().QueryInterface)(unknown.as_raw(), interface_id, output).ok() }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    class_id: *const GUID,
    interface_id: *const GUID,
    output: *mut *mut c_void,
) -> HRESULT {
    if output.is_null() {
        return E_POINTER;
    }
    unsafe {
        output.write(ptr::null_mut());
    }
    if class_id.is_null() || interface_id.is_null() {
        return E_POINTER;
    }
    let Some(action) = Action::from_clsid(unsafe { (*class_id).to_u128() }) else {
        return CLASS_E_CLASSNOTAVAILABLE;
    };
    let factory: IClassFactory = ClassFactory {
        action,
        _active: match ActiveObject::new() {
            Ok(active) => active,
            Err(error) => return error.into(),
        },
    }
    .into();
    match query_interface(&factory, interface_id, output) {
        Ok(()) => S_OK,
        Err(error) => error.into(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECTS.load(Ordering::Acquire) == 0 && SERVER_LOCKS.load(Ordering::Acquire) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};
    use windows::Win32::Foundation::E_NOINTERFACE;

    static NATIVE_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn native_test_lock() -> MutexGuard<'static, ()> {
        NATIVE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn allocated_string(value: PWSTR) -> String {
        assert!(!value.0.is_null());
        let allocated = CoTaskWide(value);
        let mut length = 0;
        while unsafe { *allocated.0.0.add(length) } != 0 {
            length += 1;
        }
        String::from_utf16(unsafe { slice::from_raw_parts(allocated.0.0, length) }).unwrap()
    }

    #[test]
    fn native_factories_create_each_action_without_starting_the_gui() {
        let _guard = native_test_lock();
        assert_eq!(DllCanUnloadNow(), S_OK);
        for action in Action::ALL {
            let class_id = GUID::from_u128(action.clsid());
            let mut raw_factory = ptr::null_mut();
            let result =
                unsafe { DllGetClassObject(&class_id, &IClassFactory::IID, &mut raw_factory) };
            assert_eq!(result, S_OK);
            assert!(!raw_factory.is_null());

            let factory = unsafe { IClassFactory::from_raw(raw_factory) };
            assert_eq!(DllCanUnloadNow(), S_FALSE);
            let command: IExplorerCommand =
                unsafe { factory.CreateInstance(None::<&IUnknown>) }.unwrap();
            assert_eq!(DllCanUnloadNow(), S_FALSE);
            assert_eq!(unsafe { command.GetCanonicalName().unwrap() }, class_id);
            assert_eq!(unsafe { command.GetFlags().unwrap() }, ECF_DEFAULT.0 as u32);
            assert_eq!(
                unsafe { command.GetState(None::<&IShellItemArray>, false).unwrap() },
                ECS_ENABLED.0 as u32
            );
            let title = unsafe { command.GetTitle(None::<&IShellItemArray>) }.unwrap();
            assert_eq!(allocated_string(title), current_title(action));
            assert_eq!(
                unsafe { command.GetIcon(None::<&IShellItemArray>) }
                    .err()
                    .map(|error| error.code()),
                Some(E_NOTIMPL)
            );
            assert_eq!(
                unsafe { command.GetToolTip(None::<&IShellItemArray>) }
                    .err()
                    .map(|error| error.code()),
                Some(E_NOTIMPL)
            );
            assert_eq!(
                unsafe { command.EnumSubCommands() }
                    .err()
                    .map(|error| error.code()),
                Some(E_NOTIMPL)
            );
            drop(factory);
            assert_eq!(DllCanUnloadNow(), S_FALSE);

            let mut raw_locked_factory = ptr::null_mut();
            assert_eq!(
                unsafe {
                    DllGetClassObject(&class_id, &IClassFactory::IID, &mut raw_locked_factory)
                },
                S_OK
            );
            let locked_factory = unsafe { IClassFactory::from_raw(raw_locked_factory) };
            unsafe { locked_factory.LockServer(true).unwrap() };
            drop(command);
            assert_eq!(DllCanUnloadNow(), S_FALSE);
            drop(locked_factory);
            assert_eq!(DllCanUnloadNow(), S_FALSE);

            let mut raw_unlocking_factory = ptr::null_mut();
            assert_eq!(
                unsafe {
                    DllGetClassObject(&class_id, &IClassFactory::IID, &mut raw_unlocking_factory)
                },
                S_OK
            );
            let unlocking_factory = unsafe { IClassFactory::from_raw(raw_unlocking_factory) };
            unsafe { unlocking_factory.LockServer(false).unwrap() };
            assert_eq!(DllCanUnloadNow(), S_FALSE);
            drop(unlocking_factory);
            assert_eq!(DllCanUnloadNow(), S_OK);
        }
    }

    #[test]
    fn native_factory_rejects_aggregation() {
        let _guard = native_test_lock();
        let class_id = GUID::from_u128(Action::Open.clsid());
        let mut raw_factory = ptr::null_mut();
        assert_eq!(
            unsafe { DllGetClassObject(&class_id, &IClassFactory::IID, &mut raw_factory) },
            S_OK
        );
        let factory = unsafe { IClassFactory::from_raw(raw_factory) };
        let outer: IUnknown = factory.cast::<IUnknown>().unwrap();
        let error = unsafe { factory.CreateInstance::<_, IExplorerCommand>(Some(&outer)) }
            .err()
            .unwrap();
        assert_eq!(error.code(), CLASS_E_NOAGGREGATION);
        drop(outer);
        drop(factory);
        assert_eq!(DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn native_factory_rejects_unknown_class_interface_and_null_pointers() {
        let _guard = native_test_lock();
        let unknown_class = GUID::from_u128(0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF);
        let mut output = ptr::null_mut();
        assert_eq!(
            unsafe { DllGetClassObject(&unknown_class, &IClassFactory::IID, &mut output,) },
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert!(output.is_null());

        let class_id = GUID::from_u128(Action::Open.clsid());
        let unknown_interface = GUID::from_u128(0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF);
        assert_eq!(
            unsafe { DllGetClassObject(&class_id, &unknown_interface, &mut output) },
            E_NOINTERFACE
        );
        assert!(output.is_null());

        assert_eq!(
            unsafe { DllGetClassObject(ptr::null(), &IClassFactory::IID, &mut output) },
            E_POINTER
        );
        assert!(output.is_null());
        assert_eq!(
            unsafe { DllGetClassObject(&class_id, ptr::null(), &mut output) },
            E_POINTER
        );
        assert!(output.is_null());
        assert_eq!(
            unsafe { DllGetClassObject(&class_id, &IClassFactory::IID, ptr::null_mut()) },
            E_POINTER
        );
        assert_eq!(DllCanUnloadNow(), S_OK);
    }
}

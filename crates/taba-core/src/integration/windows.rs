use super::*;
use std::{env, os::windows::ffi::OsStrExt, path::Component, ptr};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_CALL_NOT_IMPLEMENTED, ERROR_FILE_NOT_FOUND,
        ERROR_KEY_DELETED, ERROR_MORE_DATA, ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND,
        ERROR_SUCCESS, ERROR_TRANSACTION_NOT_ACTIVE, ERROR_TRANSACTIONAL_CONFLICT,
        ERROR_TRANSACTIONS_UNSUPPORTED_REMOTE, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{CommitTransaction, CreateTransaction, RollbackTransaction},
    System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE, REG_CREATED_NEW_KEY,
        REG_LINK, REG_OPTION_NON_VOLATILE, REG_OPTION_OPEN_LINK, REG_SZ, RegCloseKey,
        RegCreateKeyTransactedW, RegDeleteKeyTransactedW, RegDeleteValueW, RegOpenKeyExW,
        RegOpenKeyTransactedW, RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW,
    },
    UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify},
};

const PROGID: &str = "Taba.Archive";
const LEGACY_EXTENSIONS: &[&str] = &[".zip", ".7z", ".rar", ".rar5"];
const ACTIVE_ROOT: &str = "HKCU\\Software\\Classes";
const TEST_ROOT: &str = "HKCU\\Software\\TabaIntegrationTest";
const ACTION_CLASS_IDS: [&str; 6] = [
    "{B749B42A-5E11-44E9-A2C1-E75AA4490D01}",
    "{B749B42A-5E11-44E9-A2C1-E75AA4490D02}",
    "{B749B42A-5E11-44E9-A2C1-E75AA4490D03}",
    "{B749B42A-5E11-44E9-A2C1-E75AA4490D04}",
    "{B749B42A-5E11-44E9-A2C1-E75AA4490D05}",
    "{B749B42A-5E11-44E9-A2C1-E75AA4490D06}",
];
const FILE_MENU_SCOPES: &[&str] = &["*"];
const DIR_MENU_SCOPES: &[&str] = &["*", "Directory"];
const MAX_VALUE_BYTES: usize = 1024 * 1024;

pub(super) struct Platform {
    root: String,
    test_id: Option<String>,
}

struct RegistryKey(HKEY);

struct RegistryTransaction {
    handle: HANDLE,
    committed: bool,
}

impl RegistryTransaction {
    fn new() -> Result<Self> {
        let handle =
            unsafe { CreateTransaction(ptr::null_mut(), ptr::null_mut(), 0, 0, 0, 0, ptr::null()) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(registry_error(unsafe { GetLastError() }));
        }
        Ok(Self {
            handle,
            committed: false,
        })
    }

    fn commit(mut self) -> Result<()> {
        if unsafe { CommitTransaction(self.handle) } == 0 {
            return Err(registry_error(unsafe { GetLastError() }));
        }
        self.committed = true;
        Ok(())
    }
}

impl Drop for RegistryTransaction {
    fn drop(&mut self) {
        unsafe {
            if !self.committed {
                RollbackTransaction(self.handle);
            }
            CloseHandle(self.handle);
        }
    }
}

impl Drop for RegistryKey {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

impl Platform {
    pub(super) fn new() -> Result<Self> {
        let test_id = match env::var_os("TABA_INTEGRATION_TEST_ID") {
            None => None,
            Some(value) => {
                let Some(value) = value.to_str() else {
                    return Err(changed());
                };
                if value.len() != 32
                    || !value
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
                {
                    return Err(changed());
                }
                Some(value.to_owned())
            }
        };
        let root = test_id.as_ref().map_or_else(
            || ACTIVE_ROOT.to_owned(),
            |id| format!("{TEST_ROOT}\\{id}\\Classes"),
        );
        let platform = Self { root, test_id };
        platform.open_key(&platform.root, KEY_QUERY_VALUE)?;
        Ok(platform)
    }

    pub(super) fn context(&self) -> String {
        self.root.clone()
    }

    pub(super) fn render(&self, exe: &Path, selection: &Selection) -> Result<Entries> {
        validate_exe(exe)?;
        if selection
            .extensions
            .iter()
            .any(|extension| !EXTENSIONS.contains(&extension.as_str()))
            || selection
                .actions
                .iter()
                .any(|action| !Action::ALL.contains(action))
        {
            return Err(changed());
        }

        let mut entries = Entries::new();
        if selection.extensions.is_empty() && selection.actions.is_empty() {
            return Ok(entries);
        }

        if !selection.extensions.is_empty() {
            insert_string(&mut entries, format!("{PROGID}\\@"), "Taba 压缩包管理器");
            insert_wide(
                &mut entries,
                format!("{PROGID}\\DefaultIcon\\@"),
                path_value(exe, "\",0")?,
            );
            insert_wide(
                &mut entries,
                format!("{PROGID}\\shell\\open\\command\\@"),
                path_value(exe, "\" --gui -- \"%1\"")?,
            );
            for extension in &selection.extensions {
                insert_string(
                    &mut entries,
                    format!("{extension}\\OpenWithProgids\\{PROGID}"),
                    "",
                );
            }
        }

        let language = Language::default().current();
        let dll = exe.with_file_name("taba_explorer.dll");
        for action in &selection.actions {
            let action = *action;
            let class_id = action_class_id(action);
            let label = language.text(action.label());
            for scope in classic_scopes(action) {
                let verb = menu_key(scope, action);
                insert_string(&mut entries, format!("{verb}\\MUIVerb"), label);
                insert_string(
                    &mut entries,
                    format!("{verb}\\ExplorerCommandHandler"),
                    class_id,
                );
                insert_string(&mut entries, format!("{verb}\\MultiSelectModel"), "Player");
            }
            insert_path(
                &mut entries,
                format!("CLSID\\{class_id}\\InprocServer32\\@"),
                &dll,
            )?;
            insert_string(
                &mut entries,
                format!("CLSID\\{class_id}\\InprocServer32\\ThreadingModel"),
                "Apartment",
            );
        }

        Ok(entries)
    }

    pub(super) fn legacy(&self, exe: &Path) -> Result<Entries> {
        validate_exe(exe)?;
        let mut entries = Entries::new();
        insert_string(&mut entries, format!("{PROGID}\\@"), "Taba 压缩包管理器");
        insert_wide(
            &mut entries,
            format!("{PROGID}\\DefaultIcon\\@"),
            path_value(exe, "\",0")?,
        );
        insert_wide(
            &mut entries,
            format!("{PROGID}\\shell\\open\\command\\@"),
            path_value(exe, "\" --gui -- \"%1\"")?,
        );
        for extension in LEGACY_EXTENSIONS {
            insert_string(
                &mut entries,
                format!("{extension}\\OpenWithProgids\\{PROGID}"),
                "",
            );
        }
        Ok(entries)
    }

    pub(super) fn legacy_parents(&self, record: &serde_json::Value) -> Result<BTreeSet<String>> {
        if record.get("version").and_then(serde_json::Value::as_u64) != Some(1)
            || record.get("platform").and_then(serde_json::Value::as_str) != Some("windows")
        {
            return Err(changed());
        }
        let extensions = record
            .get("extensions")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(changed)?;
        let mut parents = BTreeSet::new();
        for key in [
            PROGID,
            "Taba.Archive\\DefaultIcon",
            "Taba.Archive\\shell",
            "Taba.Archive\\shell\\open",
            "Taba.Archive\\shell\\open\\command",
        ] {
            parents.insert(self.full_key(key));
        }
        for extension in LEGACY_EXTENSIONS {
            let item = extensions.get(*extension).ok_or_else(changed)?;
            let existed = item
                .get("existed")
                .and_then(serde_json::Value::as_bool)
                .ok_or_else(changed)?;
            let candidates = item
                .get("candidates")
                .and_then(serde_json::Value::as_bool)
                .ok_or_else(changed)?;
            if !existed {
                parents.insert(self.full_key(extension));
            }
            if !candidates {
                parents.insert(self.full_key(&format!("{extension}\\OpenWithProgids")));
            }
        }
        if parents.iter().any(|key| !self.allowed_created_key(key)) {
            return Err(changed());
        }
        Ok(parents)
    }

    pub(super) fn read(&self, id: &str) -> Result<Option<Entry>> {
        let (key_path, value_name) = split_id(id)?;
        let full = self.full_key(key_path);
        let Some(key) = self.open_key(&full, KEY_QUERY_VALUE)? else {
            return Ok(None);
        };
        read_value(key.0, value_name)
    }

    pub(super) fn replace(
        &self,
        id: &str,
        before: Option<&Entry>,
        after: Option<&Entry>,
    ) -> Result<()> {
        let (key_path, value_name) = split_id(id)?;
        if let Some(entry) = after {
            validate_entry(id, entry)?;
        }
        let full = self.full_key(key_path);
        let value_name = wide_null(value_name);
        // A registry transaction keeps the comparison and replacement together.
        let transaction = RegistryTransaction::new()?;
        let mut key = self.walk_key(
            &full,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            Some(&transaction),
            false,
        )?;
        let current = match &key {
            Some(key) => read_value_raw(key.0, &value_name)?,
            None => None,
        };
        if current.as_ref() != before {
            return Err(changed());
        }
        if before == after {
            return Ok(());
        }
        let Some(after) = after else {
            let Some(key) = key else {
                return Err(changed());
            };
            let status = unsafe { RegDeleteValueW(key.0, value_name.as_ptr()) };
            registry_status(status)?;
            if read_value_raw(key.0, &value_name)?.is_some() {
                return Err(changed());
            }
            return transaction.commit();
        };
        if key.is_none() {
            key = self.walk_key(
                &full,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                Some(&transaction),
                true,
            )?;
            if key.is_none() {
                return Err(changed());
            }
            if read_value_raw(key.as_ref().unwrap().0, &value_name)?.is_some() {
                return Err(changed());
            }
        }
        let key = key.unwrap();
        let status = unsafe {
            RegSetValueExW(
                key.0,
                value_name.as_ptr(),
                0,
                after.kind,
                after.data.as_ptr(),
                after.data.len() as u32,
            )
        };
        registry_status(status)?;
        if read_value_raw(key.0, &value_name)?.as_ref() != Some(after) {
            return Err(changed());
        }
        transaction.commit()
    }

    pub(super) fn missing_parents(&self, entries: &Entries) -> Result<BTreeSet<String>> {
        let mut missing = BTreeSet::new();
        for key in self.parents(entries)? {
            if self.open_key(&key, KEY_READ)?.is_none() {
                missing.insert(key);
            }
        }
        Ok(missing)
    }

    pub(super) fn parents(&self, entries: &Entries) -> Result<BTreeSet<String>> {
        let root = self.root.strip_prefix("HKCU\\").ok_or_else(changed)?;
        let prefix = self
            .parent_prefix()
            .strip_prefix("HKCU\\")
            .ok_or_else(changed)?;
        let root_parts = root.split('\\').collect::<Vec<_>>();
        let prefix_parts = prefix.split('\\').collect::<Vec<_>>();
        if !root_parts.starts_with(&prefix_parts) {
            return Err(changed());
        }
        let mut keys = BTreeSet::new();
        for id in entries.keys() {
            let (key_path, _) = split_id(id)?;
            let mut parts = root_parts.clone();
            parts.extend(key_path.split('\\'));
            for count in prefix_parts.len()..=parts.len() {
                keys.insert(format!("HKCU\\{}", parts[..count].join("\\")));
            }
        }
        Ok(keys)
    }

    pub(super) fn prune(&self, created: &BTreeSet<String>) -> Result<()> {
        if created.iter().any(|key| !self.allowed_created_key(key)) {
            return Err(changed());
        }
        let mut keys = created.iter().cloned().collect::<Vec<_>>();
        keys.sort_by_key(|key| std::cmp::Reverse(key.matches('\\').count()));
        for full in keys {
            let transaction = RegistryTransaction::new()?;
            let (parent_path, name) = full.rsplit_once('\\').ok_or_else(changed)?;
            let Some(parent) = self.open_key(parent_path, KEY_QUERY_VALUE)? else {
                continue;
            };
            let Some(key) = open_component(parent.0, name, KEY_READ, Some(&transaction))? else {
                continue;
            };
            if !key_is_empty(&key)? {
                continue;
            }
            drop(key);
            let name = wide_null(name);
            let status = unsafe {
                RegDeleteKeyTransactedW(
                    parent.0,
                    name.as_ptr(),
                    0,
                    0,
                    transaction.handle,
                    ptr::null(),
                )
            };
            match status {
                ERROR_SUCCESS => transaction.commit()?,
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => {}
                _ => return Err(registry_error(status)),
            }
        }
        Ok(())
    }

    pub(super) fn notify(&self) -> Result<()> {
        if self.test_id.is_none() {
            unsafe {
                SHChangeNotify(
                    SHCNE_ASSOCCHANGED as i32,
                    SHCNF_IDLIST,
                    ptr::null(),
                    ptr::null(),
                );
            }
        }
        Ok(())
    }

    fn full_key(&self, relative: &str) -> String {
        format!("{}\\{relative}", self.root)
    }

    fn parent_prefix(&self) -> &str {
        if self.test_id.is_some() {
            TEST_ROOT
        } else {
            ACTIVE_ROOT
        }
    }

    fn open_key(&self, full: &str, access: u32) -> Result<Option<RegistryKey>> {
        self.walk_key(full, access, None, false)
    }

    fn walk_key(
        &self,
        full: &str,
        access: u32,
        transaction: Option<&RegistryTransaction>,
        create: bool,
    ) -> Result<Option<RegistryKey>> {
        if !self.allowed_created_key(full)
            && !self
                .root
                .strip_prefix(full)
                .is_some_and(|suffix| suffix.starts_with('\\'))
        {
            return Err(changed());
        }
        let subkey = full.strip_prefix("HKCU\\").ok_or_else(changed)?;
        let mut current: Option<RegistryKey> = None;
        let mut components = subkey.split('\\').peekable();
        let mut path = String::from("HKCU");
        let mut creating = false;
        while let Some(name) = components.next() {
            path.push('\\');
            path.push_str(name);
            let parent = current.as_ref().map_or(HKEY_CURRENT_USER, |key| key.0);
            let last = components.peek().is_none();
            let wanted = if last {
                access | KEY_QUERY_VALUE
            } else {
                KEY_QUERY_VALUE
            };
            let mut key = if creating {
                // No descendant can pre-exist below a newly created key.
                None
            } else {
                open_component(parent, name, wanted, transaction.filter(|_| last))?
            };
            if key.is_none() && create {
                if !self.allowed_created_key(&path) {
                    return Err(changed());
                }
                let transaction = transaction.ok_or_else(changed)?;
                let name_wide = wide_null(name);
                let mut handle = ptr::null_mut();
                let mut disposition = 0;
                let status = unsafe {
                    RegCreateKeyTransactedW(
                        parent,
                        name_wide.as_ptr(),
                        0,
                        ptr::null(),
                        REG_OPTION_NON_VOLATILE,
                        wanted,
                        ptr::null(),
                        &mut handle,
                        &mut disposition,
                        transaction.handle,
                        ptr::null(),
                    )
                };
                registry_status(status)?;
                key = Some(RegistryKey(handle));
                // Another writer may have installed a link after our lookup.
                // Never use a concurrently opened key as the new branch.
                if disposition != REG_CREATED_NEW_KEY {
                    return Err(changed());
                }
                creating = true;
            }
            if key.is_none() {
                return Ok(None);
            }
            current = key;
        }
        Ok(current)
    }

    fn allowed_created_key(&self, full: &str) -> bool {
        if let Some(id) = &self.test_id {
            if full == TEST_ROOT {
                return true;
            }
            let anchor = format!("{TEST_ROOT}\\{id}");
            let classes = format!("{anchor}\\Classes");
            if full == anchor || full == classes {
                return true;
            }
            return full
                .strip_prefix(&format!("{classes}\\"))
                .is_some_and(allowed_relative_key);
        }
        if full == ACTIVE_ROOT {
            return true;
        }
        full.strip_prefix(&format!("{ACTIVE_ROOT}\\"))
            .is_some_and(allowed_relative_key)
    }
}

fn open_component(
    parent: HKEY,
    name: &str,
    access: u32,
    transaction: Option<&RegistryTransaction>,
) -> Result<Option<RegistryKey>> {
    if name.is_empty() || name.contains(['\\', '\0']) || matches!(name, "." | "..") {
        return Err(changed());
    }
    let name = wide_null(name);
    let mut handle = ptr::null_mut();
    // Only RegOpenKeyExW supports OPEN_LINK. Open one component at a time
    // and keep the verified handle pinned when enlisting the final key.
    let status = unsafe {
        RegOpenKeyExW(
            parent,
            name.as_ptr(),
            REG_OPTION_OPEN_LINK,
            access | KEY_QUERY_VALUE,
            &mut handle,
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
        ERROR_SUCCESS => {}
        _ => return Err(registry_error(status)),
    }
    let key = RegistryKey(handle);
    if read_value(key.0, "SymbolicLinkValue")?.is_some_and(|value| value.kind == REG_LINK) {
        return Err(changed());
    }
    if let Some(transaction) = transaction {
        let mut enlisted = ptr::null_mut();
        // An empty subkey opens a new handle to this non-predefined key.
        // ulOptions is reserved and must be zero for the transacted API.
        registry_status(unsafe {
            RegOpenKeyTransactedW(
                key.0,
                ptr::null(),
                0,
                access | KEY_QUERY_VALUE,
                &mut enlisted,
                transaction.handle,
                ptr::null(),
            )
        })?;
        return Ok(Some(RegistryKey(enlisted)));
    }
    Ok(Some(key))
}

fn key_is_empty(key: &RegistryKey) -> Result<bool> {
    let mut subkeys = 0u32;
    let mut values = 0u32;
    let status = unsafe {
        RegQueryInfoKeyW(
            key.0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
            &mut subkeys,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut values,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    registry_status(status)?;
    Ok(subkeys == 0 && values == 0)
}

fn classic_scopes(action: Action) -> &'static [&'static str] {
    match action {
        Action::Open | Action::Add | Action::Quick => DIR_MENU_SCOPES,
        Action::Here | Action::Named | Action::Extract => FILE_MENU_SCOPES,
    }
}

fn menu_key(scope: &str, action: Action) -> String {
    format!("{scope}\\shell\\Taba.{}", action.key())
}

fn action_for_menu_key(key: &str) -> Option<Action> {
    Action::ALL.into_iter().find(|action| {
        classic_scopes(*action)
            .iter()
            .any(|scope| key == menu_key(scope, *action))
    })
}

fn action_for_clsid_key(key: &str) -> Option<Action> {
    Action::ALL
        .into_iter()
        .find(|action| key == format!("CLSID\\{}\\InprocServer32", action_class_id(*action)))
}

fn action_class_id(action: Action) -> &'static str {
    ACTION_CLASS_IDS[action.index()]
}

fn validate_exe(exe: &Path) -> Result<()> {
    if !exe.is_absolute()
        || exe.file_name().is_none()
        || exe
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        || exe
            .as_os_str()
            .encode_wide()
            .any(|unit| unit == 0 || unit == b'"' as u16)
    {
        return Err(changed());
    }
    Ok(())
}

fn insert_string(entries: &mut Entries, id: String, value: &str) {
    let mut units = value.encode_utf16().collect::<Vec<_>>();
    insert_wide(entries, id, {
        units.push(0);
        units
    });
}

fn insert_path(entries: &mut Entries, id: String, path: &Path) -> Result<()> {
    let mut units = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if units.is_empty() || units.contains(&0) {
        return Err(changed());
    }
    units.push(0);
    insert_wide(entries, id, units);
    Ok(())
}

fn insert_wide(entries: &mut Entries, id: String, units: Vec<u16>) {
    let mut data = Vec::with_capacity(units.len() * 2);
    for unit in units {
        data.extend_from_slice(&unit.to_le_bytes());
    }
    entries.insert(id, Entry { data, kind: REG_SZ });
}

fn path_value(path: &Path, suffix: &str) -> Result<Vec<u16>> {
    let mut value = vec![b'"' as u16];
    let path_units = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if path_units.is_empty()
        || path_units
            .iter()
            .any(|unit| *unit == 0 || *unit == b'"' as u16)
    {
        return Err(changed());
    }
    value.extend(path_units);
    value.extend(suffix.encode_utf16());
    value.push(0);
    Ok(value)
}

fn wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn split_id(id: &str) -> Result<(&str, &str)> {
    let (key, value) = id.rsplit_once('\\').ok_or_else(changed)?;
    if key.is_empty() || value.is_empty() || !allowed_id(key, value) {
        return Err(changed());
    }
    Ok((key, if value == "@" { "" } else { value }))
}

fn allowed_id(key: &str, value: &str) -> bool {
    if key == PROGID || key == format!("{PROGID}\\DefaultIcon") {
        return value == "@";
    }
    if key == format!("{PROGID}\\shell\\open\\command") {
        return value == "@";
    }
    if let Some(extension) = key.strip_suffix("\\OpenWithProgids") {
        return EXTENSIONS.contains(&extension) && value == PROGID;
    }
    if action_for_menu_key(key).is_some() {
        return matches!(
            value,
            "MUIVerb" | "ExplorerCommandHandler" | "MultiSelectModel"
        );
    }
    if action_for_clsid_key(key).is_some() {
        return matches!(value, "@" | "ThreadingModel");
    }
    false
}

fn allowed_relative_key(key: &str) -> bool {
    if key.is_empty() {
        return false;
    }
    let mut candidates = BTreeSet::new();
    for id in known_ids() {
        let Some((key_path, _)) = id.rsplit_once('\\') else {
            continue;
        };
        let mut current = String::new();
        for part in key_path.split('\\') {
            if part.is_empty() {
                continue;
            }
            if !current.is_empty() {
                current.push('\\');
            }
            current.push_str(part);
            candidates.insert(current.clone());
        }
    }
    candidates.contains(key)
}

fn known_ids() -> Vec<String> {
    let mut ids = vec![
        format!("{PROGID}\\@"),
        format!("{PROGID}\\DefaultIcon\\@"),
        format!("{PROGID}\\shell\\open\\command\\@"),
    ];
    for extension in EXTENSIONS {
        ids.push(format!("{extension}\\OpenWithProgids\\{PROGID}"));
    }
    for action in Action::ALL {
        for scope in classic_scopes(action) {
            let verb = menu_key(scope, action);
            ids.extend([
                format!("{verb}\\MUIVerb"),
                format!("{verb}\\ExplorerCommandHandler"),
                format!("{verb}\\MultiSelectModel"),
            ]);
        }
        let class_id = action_class_id(action);
        ids.extend([
            format!("CLSID\\{class_id}\\InprocServer32\\@"),
            format!("CLSID\\{class_id}\\InprocServer32\\ThreadingModel"),
        ]);
    }
    ids
}

fn validate_entry(id: &str, entry: &Entry) -> Result<()> {
    if entry.kind != REG_SZ
        || entry.data.len() < 2
        || entry.data.len() > MAX_VALUE_BYTES
        || entry.data.len() % 2 != 0
    {
        return Err(changed());
    }
    let units = entry
        .data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .collect::<Vec<_>>();
    if units.last() != Some(&0) || units[..units.len() - 1].contains(&0) {
        return Err(changed());
    }
    let value = String::from_utf16(&units[..units.len() - 1]).map_err(|_| changed())?;
    let (key, name) = id.rsplit_once('\\').ok_or_else(changed)?;
    let name = if name == "@" { "" } else { name };
    let valid = if key == PROGID && name.is_empty() {
        value == "Taba 压缩包管理器"
    } else if key == format!("{PROGID}\\DefaultIcon") && name.is_empty() {
        valid_quoted_path(&value, "\",0")
    } else if key == format!("{PROGID}\\shell\\open\\command") && name.is_empty() {
        valid_quoted_path(&value, "\" --gui -- \"%1\"")
    } else if let Some(extension) = key.strip_suffix("\\OpenWithProgids") {
        EXTENSIONS.contains(&extension) && name == PROGID && value.is_empty()
    } else if let Some(action) = action_for_menu_key(key) {
        match name {
            "MUIVerb" => !value.is_empty() && !value.chars().any(char::is_control),
            "ExplorerCommandHandler" => value == action_class_id(action),
            "MultiSelectModel" => value == "Player",
            _ => false,
        }
    } else if action_for_clsid_key(key).is_some() {
        match name {
            "" => valid_dll_path(&value),
            "ThreadingModel" => value == "Apartment",
            _ => false,
        }
    } else {
        false
    };
    if valid { Ok(()) } else { Err(changed()) }
}

fn valid_quoted_path(value: &str, suffix: &str) -> bool {
    let Some(path) = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix(suffix))
    else {
        return false;
    };
    !path.is_empty()
        && !path.contains('"')
        && !path.chars().any(char::is_control)
        && Path::new(path).is_absolute()
}

fn valid_dll_path(value: &str) -> bool {
    let path = Path::new(value);
    !value.contains('"')
        && !value.chars().any(char::is_control)
        && path.is_absolute()
        && path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("taba_explorer.dll"))
}

fn read_value(key: HKEY, value_name: &str) -> Result<Option<Entry>> {
    let value_name = wide_null(value_name);
    read_value_raw(key, &value_name)
}

fn read_value_raw(key: HKEY, value_name: &[u16]) -> Result<Option<Entry>> {
    let mut kind = 0u32;
    let mut size = 0u32;
    let status = unsafe {
        RegQueryValueExW(
            key,
            value_name.as_ptr(),
            ptr::null(),
            &mut kind,
            ptr::null_mut(),
            &mut size,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(registry_error(status));
    }
    if size as usize > MAX_VALUE_BYTES {
        return Err(changed());
    }
    for _ in 0..3 {
        let mut data = vec![0u8; size as usize];
        let mut actual = size;
        let status = unsafe {
            RegQueryValueExW(
                key,
                value_name.as_ptr(),
                ptr::null(),
                &mut kind,
                if data.is_empty() {
                    ptr::null_mut()
                } else {
                    data.as_mut_ptr()
                },
                &mut actual,
            )
        };
        if status == ERROR_MORE_DATA {
            if actual as usize > MAX_VALUE_BYTES {
                return Err(changed());
            }
            size = actual;
            continue;
        }
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS || actual as usize > data.len() {
            return Err(registry_error(status));
        }
        data.truncate(actual as usize);
        return Ok(Some(Entry { data, kind }));
    }
    Err(changed())
}

fn registry_status(status: u32) -> Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(registry_error(status))
    }
}

fn changed() -> Error {
    Error::msg(Code::Changed, "integration.changed")
}

fn registry_error(status: u32) -> Error {
    match status {
        ERROR_ACCESS_DENIED => Error::msg(Code::Permission, "integration.unavailable"),
        ERROR_FILE_NOT_FOUND
        | ERROR_PATH_NOT_FOUND
        | ERROR_KEY_DELETED
        | ERROR_TRANSACTIONAL_CONFLICT
        | ERROR_TRANSACTION_NOT_ACTIVE => changed(),
        ERROR_NOT_SUPPORTED
        | ERROR_CALL_NOT_IMPLEMENTED
        | ERROR_TRANSACTIONS_UNSUPPORTED_REMOTE => {
            Error::msg(Code::Unsupported, "integration.unavailable")
        }
        _ => Error::msg(Code::Io, "integration.unavailable"),
    }
}

#[cfg(unix)]
use anyhow::Context;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(unix)]
use std::path::Component;
use std::path::Path;

/// Where an environment variable came from.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
enum EnvSource {
    /// Inherited from the base environment.
    BaseEnv,
    /// Set explicitly by the caller.
    Explicit,
}

/// Whether the pty becomes the child's controlling terminal.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum ControllingTty {
    /// Make the pty the child's controlling terminal. This is usually what
    /// you want.
    #[default]
    Acquire,
    /// Leave the child without the pty as its controlling terminal, which may
    /// be needed when crossing container boundaries (eg: flatpak) to work
    /// around issues like:
    /// <https://github.com/flatpak/flatpak/issues/3697>
    /// <https://github.com/flatpak/flatpak/issues/3285>
    Skip,
}

/// Used to deal with Windows having case-insensitive environment variables.
#[derive(Clone, Debug, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
struct EnvEntry {
    /// Whether this environment variable came from the base environment, as
    /// opposed to having been explicitly set by the caller.
    source: EnvSource,

    /// For case-insensitive platforms, the environment variable key in its preferred casing.
    preferred_key: OsString,

    /// The environment variable value.
    value: OsString,
}

impl EnvEntry {
    fn map_key(k: OsString) -> OsString {
        if cfg!(windows) {
            // Best-effort lowercase transformation of an os string
            match k.into_string() {
                Ok(s) => s.to_lowercase().into(),
                Err(k) => k,
            }
        } else {
            k
        }
    }
}

#[cfg(unix)]
fn get_shell() -> String {
    use nix::unistd::{AccessFlags, User, access, getuid};

    // `User::from_uid` uses the re-entrant `getpwuid_r` and returns owned
    // data, so concurrent lookups in other threads cannot overwrite it. A
    // failed lookup is treated like a missing entry.
    if let Ok(Some(user)) = User::from_uid(getuid()) {
        match user.shell.to_str().map(str::to_owned) {
            None => {
                log::warn!(
                    "passwd database shell could not be \
                     represented as utf-8, \
                     falling back to /bin/sh"
                );
            }
            Some(shell) => {
                if let Err(err) = access(Path::new(&shell), AccessFlags::X_OK) {
                    log::warn!(
                        "passwd database shell={shell:?} which is \
                         not executable ({err:#}), falling back to /bin/sh"
                    );
                } else {
                    return shell;
                }
            }
        }
    }
    "/bin/sh".into()
}

fn get_base_env() -> BTreeMap<OsString, EnvEntry> {
    let mut env: BTreeMap<OsString, EnvEntry> = std::env::vars_os()
        .map(|(key, value)| {
            (
                EnvEntry::map_key(key.clone()),
                EnvEntry {
                    source: EnvSource::BaseEnv,
                    preferred_key: key,
                    value,
                },
            )
        })
        .collect();

    #[cfg(unix)]
    {
        let key = EnvEntry::map_key("SHELL".into());
        // Only set the value of SHELL if it isn't already set
        if !env.contains_key(&key) {
            env.insert(
                EnvEntry::map_key("SHELL".into()),
                EnvEntry {
                    source: EnvSource::BaseEnv,
                    preferred_key: "SHELL".into(),
                    value: get_shell().into(),
                },
            );
        }
    }

    #[cfg(windows)]
    add_windows_registry_env(&mut env);

    env
}

/// Reads a registry value as a string, expanding `%VAR%` references in
/// `REG_EXPAND_SZ` values.
#[cfg(windows)]
fn reg_value_to_string(value: &winreg::RegValue) -> anyhow::Result<OsString> {
    use conv2::ValueFrom;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    use winreg::enums::RegType;
    use winreg::types::FromRegValue;
    match value.vtype {
        RegType::REG_EXPAND_SZ => {
            // Decode rather than reinterpret: `value.bytes` is a `Vec<u8>`
            // with no 2-byte alignment guarantee, so viewing it as `[u16]`
            // in place would be undefined behaviour.
            let (pairs, _) = value.bytes.as_chunks::<2>();
            let mut src: Vec<u16> = pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
            // `ExpandEnvironmentStringsW` reads up to a NUL terminator.
            if src.last() != Some(&0) {
                src.push(0);
            }
            // SAFETY: `src` is NUL-terminated (ensured above) and live for
            // the call; a null destination with size 0 asks only for the
            // required length.
            let size = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), std::ptr::null_mut(), 0) };
            let mut buf = vec![
                0u16;
                usize::value_from(size).map_err(|e| anyhow::anyhow!(
                    "expanded size {size} too large: {e}"
                ))? + 1
            ];
            let buf_len = u32::value_from(buf.len()).map_err(|e| {
                anyhow::anyhow!("expansion buffer length {} too large: {e}", buf.len())
            })?;
            // SAFETY: `src` is NUL-terminated and live for the call, and
            // `buf` is a writable buffer of exactly `buf_len` `u16`s.
            unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), buf_len) };

            let mut buf = buf.as_slice();
            while matches!(buf.last(), Some(0)) {
                buf = &buf[0..buf.len() - 1];
            }
            Ok(OsString::from_wide(buf))
        }
        _ => Ok(OsString::from_reg_value(value)?),
    }
}

/// Which registry environment a variable was read from.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug)]
enum RegistryScope {
    /// The machine-wide settings.
    System,
    /// The current user's settings.
    User,
}

/// Adds a variable read from the registry to `env`.
///
/// Only the scope and the name are logged, never the value: people keep tokens
/// and passwords in these settings, and a trace log is what gets attached to a
/// bug report.
#[cfg(any(windows, test))]
fn insert_registry_variable(
    env: &mut BTreeMap<OsString, EnvEntry>,
    scope: RegistryScope,
    name: String,
    value: OsString,
) {
    log::trace!("adding {scope:?} env: {name:?}");
    env.insert(
        EnvEntry::map_key(name.clone().into()),
        EnvEntry {
            source: EnvSource::BaseEnv,
            preferred_key: name.into(),
            value,
        },
    );
}

/// Merge the system and user environment from the registry into `env`,
/// so a spawned shell sees variables set since this process started.
#[cfg(windows)]
fn add_windows_registry_env(env: &mut BTreeMap<OsString, EnvEntry>) {
    use std::os::windows::ffi::OsStringExt;
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    fn to_units(value: &OsStr) -> Vec<u16> {
        value.encode_wide().collect()
    }

    let inherited_path = env.get(&EnvEntry::map_key("PATH".into())).cloned();
    let mut registry_path: Option<Vec<u16>> = None;

    if let Ok(sys_env) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("System\\CurrentControlSet\\Control\\Session Manager\\Environment")
    {
        for (name, value) in sys_env.enum_values().flatten() {
            {
                if name.eq_ignore_ascii_case("username") {
                    continue;
                }
                if let Ok(value) = reg_value_to_string(&value) {
                    if name.eq_ignore_ascii_case("path") {
                        registry_path = Some(merge_path_units(None, &to_units(&value)));
                        continue;
                    }
                    insert_registry_variable(env, RegistryScope::System, name, value);
                }
            }
        }
    }

    if let Ok(sys_env) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Environment") {
        for (name, value) in sys_env.enum_values().flatten() {
            {
                if let Ok(value) = reg_value_to_string(&value) {
                    if name.eq_ignore_ascii_case("path") {
                        // The system path comes first, then the user path.
                        registry_path = Some(merge_path_units(
                            registry_path.as_deref(),
                            &to_units(&value),
                        ));
                        continue;
                    }

                    insert_registry_variable(env, RegistryScope::User, name, value);
                }
            }
        }
    }

    // The `PATH` of the process that launched freminal comes first: whoever
    // started it (a dev shell, a script, a parent terminal) chose those
    // entries on purpose, and the registry value only describes the machine
    // and user defaults. The registry entries follow, without duplicates.
    if let Some(registry_path) = registry_path {
        let value = match inherited_path.as_ref() {
            Some(entry) => merge_path_units(Some(&to_units(&entry.value)), &registry_path),
            None => registry_path,
        };
        env.insert(
            EnvEntry::map_key("PATH".into()),
            EnvEntry {
                source: EnvSource::BaseEnv,
                preferred_key: inherited_path
                    .map_or_else(|| OsString::from("Path"), |entry| entry.preferred_key),
                value: OsString::from_wide(&value),
            },
        );
    }
}

/// Splits a Windows search path into its entries at every `;` outside double
/// quotes, as `std::env::split_paths` does: a `"` toggles the quoted state and
/// stays in the entry, so `"C:\A;X";C:\B` is two entries and the first keeps
/// its quotes and its `;`. A quote that never closes runs to the end of the
/// string.
#[cfg(any(windows, test))]
fn split_path_units(units: &[u16]) -> Vec<&[u16]> {
    let separator = u16::from(b';');
    let quote = u16::from(b'"');
    let mut entries = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    for (index, unit) in units.iter().enumerate() {
        if *unit == quote {
            quoted = !quoted;
        } else if *unit == separator && !quoted {
            entries.push(&units[start..index]);
            start = index + 1;
        }
    }
    entries.push(&units[start..]);
    entries
}

/// Join the `;`-separated entries of `first` and then `second` into one
/// search path, dropping empty entries and any entry already seen, compared
/// case-insensitively. Entries keep the casing they were first seen with.
/// A `;` inside double quotes does not separate entries, matching
/// `std::env::split_paths`, which `search_path` uses. Each input is split on
/// its own, so a quote that never closes ends with its own string rather than
/// absorbing the next input. Every entry is reduced to the directory
/// `split_paths` reads from it (all quotes removed) and written the way
/// `std::env::join_paths` does: bare, or in quotes only when the directory
/// contains a `;`. So `"C:\Tools"` and `C:\Tools` are one directory, written
/// bare, and splitting the result gives back the merged directories, in
/// order. An entry that is empty once its quotes are removed is dropped. Works
/// on UTF-16 code units, the form Windows stores paths in, so it needs no
/// lossy conversion.
#[cfg(any(windows, test))]
fn merge_path_units(first: Option<&[u16]>, second: &[u16]) -> Vec<u16> {
    let separator = u16::from(b';');
    let quote = u16::from(b'"');
    let mut seen = std::collections::HashSet::new();
    let mut result: Vec<u16> = Vec::new();
    for entry in first
        .into_iter()
        .chain(std::iter::once(second))
        .flat_map(split_path_units)
    {
        let unquoted: Vec<u16> = entry
            .iter()
            .copied()
            .filter(|unit| *unit != quote)
            .collect();
        if unquoted.is_empty() {
            continue;
        }
        // Malformed entries fold ASCII only, so distinct ones never collapse
        // to the same replacement character.
        let key: Vec<u16> = String::from_utf16(&unquoted).map_or_else(
            |_| {
                unquoted
                    .iter()
                    .map(|unit| {
                        if (u16::from(b'A')..=u16::from(b'Z')).contains(unit) {
                            unit + 32
                        } else {
                            *unit
                        }
                    })
                    .collect()
            },
            |text| text.to_lowercase().encode_utf16().collect(),
        );
        if seen.insert(key) {
            if !result.is_empty() {
                result.push(separator);
            }
            // The form `std::env::join_paths` writes: bare, or quoted when
            // the directory itself contains the separator.
            if unquoted.contains(&separator) {
                result.push(quote);
                result.extend_from_slice(&unquoted);
                result.push(quote);
            } else {
                result.extend_from_slice(&unquoted);
            }
        }
    }
    result
}

/// The text reported when `CreateProcessW` fails to start `program`.
///
/// The arguments are deliberately not taken: they can hold tokens and
/// passwords, and this text is both logged and shown to the user. The program
/// and the working directory stay because they are what explains a failed
/// start.
#[cfg(any(windows, test))]
pub(crate) fn spawn_failure_message(
    program: &OsStr,
    cwd: Option<&OsStr>,
    error: &std::io::Error,
) -> String {
    let program = program.display();
    cwd.map_or_else(
        || format!("CreateProcessW `{program}` failed: {error}"),
        |cwd| {
            format!(
                "CreateProcessW `{program}` in cwd `{}` failed: {error}",
                cwd.display()
            )
        },
    )
}

/// Rejects an argument after the program (`args[0]`) that holds a NUL, which a
/// NUL-terminated command line cannot carry.
///
/// The error names the argument by its index in `args`, so 1 is the first one
/// after the program, and never quotes it: it can be a token or a password.
#[cfg(any(windows, test))]
fn reject_nul_arguments(args: &[OsString]) -> anyhow::Result<()> {
    for (index, arg) in args.iter().enumerate().skip(1) {
        anyhow::ensure!(
            !arg.as_encoded_bytes().contains(&0),
            "command line argument {index} contains a NUL character"
        );
    }
    Ok(())
}

/// `CommandBuilder` is used to prepare a command to be spawned into a pty.
/// The interface is intentionally similar to that of `std::process::Command`.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct CommandBuilder {
    args: Vec<OsString>,
    envs: BTreeMap<OsString, EnvEntry>,
    cwd: Option<OsString>,
    #[cfg(unix)]
    pub(crate) umask: Option<libc::mode_t>,
    controlling_tty: ControllingTty,
}

impl CommandBuilder {
    /// Create a new builder instance with argv\[0\] set to the specified
    /// program.
    pub fn new<S: AsRef<OsStr>>(program: S) -> Self {
        Self {
            args: vec![program.as_ref().to_owned()],
            envs: get_base_env(),
            cwd: None,
            #[cfg(unix)]
            umask: None,
            controlling_tty: ControllingTty::Acquire,
        }
    }

    /// Create a new builder instance from a pre-built argument vector
    #[must_use]
    pub fn from_argv(args: Vec<OsString>) -> Self {
        Self {
            args,
            envs: get_base_env(),
            cwd: None,
            #[cfg(unix)]
            umask: None,
            controlling_tty: ControllingTty::Acquire,
        }
    }

    /// Set whether the pty becomes the child's controlling terminal.
    /// The default is [`ControllingTty::Acquire`], which is usually what you
    /// want; see [`ControllingTty::Skip`] for when it is not.
    pub const fn set_controlling_tty(&mut self, controlling_tty: ControllingTty) {
        self.controlling_tty = controlling_tty;
    }

    #[must_use]
    pub const fn get_controlling_tty(&self) -> ControllingTty {
        self.controlling_tty
    }

    /// Create a new builder instance that will run some idea of a default
    /// program.  Such a builder will panic if `arg` is called on it.
    #[must_use]
    pub fn new_default_prog() -> Self {
        Self {
            args: vec![],
            envs: get_base_env(),
            cwd: None,
            #[cfg(unix)]
            umask: None,
            controlling_tty: ControllingTty::Acquire,
        }
    }

    /// Returns true if this builder was created via `new_default_prog`
    #[must_use]
    pub const fn is_default_prog(&self) -> bool {
        self.args.is_empty()
    }

    /// Append an argument to the current command line.
    ///
    /// # Errors
    ///
    /// Returns an error if called on a builder created via `new_default_prog`.
    pub fn arg<S: AsRef<OsStr>>(&mut self, arg: S) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.is_default_prog(),
            "attempted to add args to a default_prog builder"
        );
        self.args.push(arg.as_ref().to_owned());
        Ok(())
    }

    /// If a builder `is_default_prog`, then this function can be used to
    /// set the actual prog that should be used.
    /// This is intended to facilitate plumbing through the handling
    /// of the underlying default prog when merging together supplemental
    /// env and cwd information.
    /// You will not typically use this method in your own code.
    ///
    /// # Errors
    ///
    /// Returns an error if called on a non-`default_prog` builder.
    pub fn replace_default_prog(
        &mut self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.is_default_prog(),
            "attempted to replace_default_prog on a non-default_prog builder"
        );

        for arg in args {
            self.args.push(arg.as_ref().to_owned());
        }
        Ok(())
    }

    /// Append a sequence of arguments to the current command line
    ///
    /// # Errors
    ///
    /// Returns an error if called on a builder created via `new_default_prog`.
    pub fn args<I, S>(&mut self, args: I) -> anyhow::Result<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for arg in args {
            self.arg(arg)?;
        }
        Ok(())
    }

    #[must_use]
    pub const fn get_argv(&self) -> &Vec<OsString> {
        &self.args
    }

    pub const fn get_argv_mut(&mut self) -> &mut Vec<OsString> {
        &mut self.args
    }

    /// Override the value of an environmental variable
    pub fn env<K, V>(&mut self, key: K, value: V)
    where
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        let key: OsString = key.as_ref().into();
        let value: OsString = value.as_ref().into();
        self.envs.insert(
            EnvEntry::map_key(key.clone()),
            EnvEntry {
                source: EnvSource::Explicit,
                preferred_key: key,
                value,
            },
        );
    }

    pub fn env_remove<K>(&mut self, key: K)
    where
        K: AsRef<OsStr>,
    {
        let key = key.as_ref().into();
        self.envs.remove(&EnvEntry::map_key(key));
    }

    pub fn env_clear(&mut self) {
        self.envs.clear();
    }

    pub fn get_env<K>(&self, key: K) -> Option<&OsStr>
    where
        K: AsRef<OsStr>,
    {
        let key = key.as_ref().into();
        self.envs.get(&EnvEntry::map_key(key)).map(
            |EnvEntry {
                 source: _,
                 preferred_key: _,
                 value,
             }| value.as_os_str(),
        )
    }

    pub fn cwd<D>(&mut self, dir: D)
    where
        D: AsRef<OsStr>,
    {
        self.cwd = Some(dir.as_ref().to_owned());
    }

    pub fn clear_cwd(&mut self) {
        self.cwd.take();
    }

    #[must_use]
    pub const fn get_cwd(&self) -> Option<&OsString> {
        self.cwd.as_ref()
    }

    /// Iterate over the configured environment. Only includes environment
    /// variables set by the caller via `env`, not variables set in the base
    /// environment.
    pub fn iter_extra_env_as_str(&self) -> impl Iterator<Item = (&str, &str)> {
        self.envs.values().filter_map(
            |EnvEntry {
                 source,
                 preferred_key,
                 value,
             }| match source {
                EnvSource::BaseEnv => None,
                EnvSource::Explicit => {
                    let key = preferred_key.to_str()?;
                    let value = value.to_str()?;
                    Some((key, value))
                }
            },
        )
    }

    pub fn iter_full_env_as_str(&self) -> impl Iterator<Item = (&str, &str)> {
        self.envs.values().filter_map(
            |EnvEntry {
                 preferred_key,
                 value,
                 ..
             }| {
                let key = preferred_key.to_str()?;
                let value = value.to_str()?;
                Some((key, value))
            },
        )
    }

    /// Return the configured command and arguments as a single string,
    /// quoted per the unix shell conventions.
    ///
    /// # Errors
    ///
    /// Returns an error if an argument is not valid UTF-8.
    pub fn as_unix_command_line(&self) -> anyhow::Result<String> {
        let mut strs = vec![];
        for arg in &self.args {
            let s = arg
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("argument cannot be represented as utf8"))?;
            strs.push(s);
        }
        Ok(shell_words::join(strs))
    }
}

#[cfg(unix)]
impl CommandBuilder {
    pub const fn umask(&mut self, mask: Option<libc::mode_t>) {
        self.umask = mask;
    }

    fn resolve_path(&self) -> Option<&OsStr> {
        self.get_env("PATH")
    }

    fn search_path(&self, exe: &OsStr, cwd: &OsStr) -> anyhow::Result<OsString> {
        use nix::unistd::{AccessFlags, access};

        let exe_path: &Path = exe.as_ref();
        if exe_path.is_relative() {
            let cwd: &Path = cwd.as_ref();
            let mut errors = vec![];

            // If the requested executable is explicitly relative to cwd,
            // then check only there.
            if is_cwd_relative_path(exe_path) {
                let abs_path = cwd.join(exe_path);

                if abs_path.is_dir() {
                    anyhow::bail!(
                        "Unable to spawn {} because it is a directory",
                        abs_path.display()
                    );
                } else if access(&abs_path, AccessFlags::X_OK).is_ok() {
                    return Ok(abs_path.into_os_string());
                } else if access(&abs_path, AccessFlags::F_OK).is_ok() {
                    anyhow::bail!(
                        "Unable to spawn {} because it is not executable",
                        abs_path.display()
                    );
                }

                anyhow::bail!(
                    "Unable to spawn {} because it does not exist",
                    abs_path.display()
                );
            }

            if let Some(path) = self.resolve_path() {
                for path in std::env::split_paths(&path) {
                    let candidate = cwd.join(&path).join(exe);

                    if candidate.is_dir() {
                        errors.push(format!("{} exists but is a directory", candidate.display()));
                    } else if access(&candidate, AccessFlags::X_OK).is_ok() {
                        return Ok(candidate.into_os_string());
                    } else if access(&candidate, AccessFlags::F_OK).is_ok() {
                        errors.push(format!(
                            "{} exists but is not executable",
                            candidate.display()
                        ));
                    }
                }
                errors.push(format!(
                    "No viable candidates found in PATH {}",
                    path.display()
                ));
            } else {
                errors.push("Unable to resolve the PATH".to_string());
            }
            anyhow::bail!(
                "Unable to spawn {} because:\n{}",
                exe_path.display(),
                errors.join(".\n")
            );
        } else if exe_path.is_dir() {
            anyhow::bail!(
                "Unable to spawn {} because it is a directory",
                exe_path.display()
            );
        }
        if let Err(err) = access(exe_path, AccessFlags::X_OK) {
            if access(exe_path, AccessFlags::F_OK).is_ok() {
                anyhow::bail!(
                    "Unable to spawn {} because it is not executable ({err:#})",
                    exe_path.display()
                );
            }
            anyhow::bail!(
                "Unable to spawn {} because it doesn't exist on the filesystem ({err:#})",
                exe_path.display()
            );
        }

        Ok(exe.to_owned())
    }

    /// Convert the `CommandBuilder` to a `std::process::Command` instance.
    pub(crate) fn as_command(&self) -> anyhow::Result<std::process::Command> {
        use std::os::unix::process::CommandExt;

        let home = self.get_home_dir()?;
        // A child whose working directory does not exist fails to start at
        // all, so a missing home directory falls back to the root directory.
        let dir: &OsStr = self
            .cwd
            .as_deref()
            .filter(|dir| std::path::Path::new(dir).is_dir())
            .or_else(|| {
                let home: &OsStr = home.as_ref();
                std::path::Path::new(home).is_dir().then_some(home)
            })
            .unwrap_or_else(|| OsStr::new("/"));
        let shell = self.get_shell();

        let mut cmd = if self.is_default_prog() {
            let mut cmd = std::process::Command::new(&shell);

            // Run the shell as a login shell by prefixing the shell's
            // basename with `-` and setting that as argv0
            let basename = shell.rsplit('/').next().unwrap_or(&shell);
            cmd.arg0(format!("-{basename}"));
            cmd
        } else {
            let resolved = self.search_path(&self.args[0], dir)?;
            let mut cmd = std::process::Command::new(&resolved);
            cmd.arg0(&self.args[0]);
            cmd.args(&self.args[1..]);
            cmd
        };

        cmd.current_dir(dir);

        cmd.env_clear();
        cmd.env("SHELL", shell);
        cmd.envs(self.envs.values().map(
            |EnvEntry {
                 source: _,
                 preferred_key,
                 value,
             }| (preferred_key.as_os_str(), value.as_os_str()),
        ));

        Ok(cmd)
    }

    /// Determine which shell to run.
    /// We take the contents of the $SHELL env var first, then
    /// fall back to looking it up from the password database.
    pub fn get_shell(&self) -> String {
        use nix::unistd::{AccessFlags, access};

        if let Some(shell) = self.get_env("SHELL").and_then(OsStr::to_str) {
            match access(shell, AccessFlags::X_OK) {
                Ok(()) => return shell.into(),
                Err(err) => log::warn!(
                    "$SHELL does not name an executable file ({err:#}), \
                     falling back to password db lookup"
                ),
            }
        }

        get_shell()
    }

    fn get_home_dir(&self) -> anyhow::Result<String> {
        if let Some(home_dir) = self.get_env("HOME").and_then(OsStr::to_str) {
            return Ok(home_dir.into());
        }

        passwd_home_dir()
    }
}

/// The current user's home directory from the passwd database, or `/` when the
/// user has no entry. This is a free function so that no method of the
/// (deserializable) `CommandBuilder` contains `unsafe`.
#[cfg(unix)]
fn passwd_home_dir() -> anyhow::Result<String> {
    use nix::unistd::{User, getuid};

    // `User::from_uid` uses the re-entrant `getpwuid_r` and returns owned
    // data, so concurrent lookups in other threads cannot overwrite it. A
    // failed lookup is treated like a missing entry.
    let Ok(Some(user)) = User::from_uid(getuid()) else {
        return Ok("/".into());
    };
    user.dir
        .to_str()
        .map(str::to_owned)
        .context("failed to resolve home dir")
}

/// Splits a `PATHEXT` value into extensions that each carry exactly one
/// leading `.`.
///
/// Entries are separated by `;`. Surrounding whitespace is trimmed, empty
/// entries and a lone `.` are dropped, and an entry written without its dot
/// (`EXE`) gains one. The value is converted with `to_string_lossy`, so an
/// entry that is not valid Unicode can never match a file name and is
/// harmless.
#[cfg(any(windows, test))]
fn pathext_extensions(pathext: &OsStr) -> Vec<String> {
    pathext
        .to_string_lossy()
        .split(';')
        .filter_map(|entry| {
            let bare = entry.trim().trim_start_matches('.');
            if bare.is_empty() {
                None
            } else {
                Some(format!(".{bare}"))
            }
        })
        .collect()
}

/// Whether the final extension of `exe` is one of `extensions` (as produced by
/// [`pathext_extensions`], each with its leading `.`), compared
/// case-insensitively. `pip3.12` has the extension `.12`, which is no
/// `PATHEXT` entry; `tool.exe` and `grunt.CMD` have one.
#[cfg(any(windows, test))]
fn has_pathext_extension(exe: &OsStr, extensions: &[String]) -> bool {
    let Some(extension) = Path::new(exe).extension() else {
        return false;
    };
    let dotted = format!(".{}", extension.to_string_lossy()).to_lowercase();
    extensions.iter().any(|ext| ext.to_lowercase() == dotted)
}

/// The file names `search_path` tries, in order, in each `PATH` directory.
///
/// A name whose final extension is a `PATHEXT` entry is tried as written and
/// never extended: `CreateProcessW` and `SearchPathW` add an extension only to
/// a name that has none, so `tool.exe` is that file and `tool.exe.exe` is not a
/// candidate. Any other name gets each extension appended to the whole name, in
/// `PATHEXT` order, and then the name itself. Extensions come first because a
/// package manager can leave an extensionless shell script next to `name.cmd`,
/// and `CreateProcessW` cannot run the script. Appending to the whole name
/// rather than replacing an existing extension makes `pip3.12` find
/// `pip3.12.exe`, not `pip3.exe`.
#[cfg(any(windows, test))]
fn names_to_try(exe: &OsStr, extensions: &[String]) -> Vec<OsString> {
    if has_pathext_extension(exe, extensions) {
        return vec![exe.to_owned()];
    }
    let mut names: Vec<OsString> = extensions
        .iter()
        .map(|ext| {
            let mut name = exe.to_owned();
            name.push(ext);
            name
        })
        .collect();
    names.push(exe.to_owned());
    names
}

#[cfg(windows)]
impl CommandBuilder {
    fn search_path(&self, exe: &OsStr) -> OsString {
        if let Some(path) = self.get_env("PATH") {
            let extensions = pathext_extensions(
                self.get_env("PATHEXT")
                    .unwrap_or_else(|| OsStr::new(".EXE")),
            );
            let names = names_to_try(exe, &extensions);
            for dir in std::env::split_paths(&path) {
                // The first candidate that is a file wins; directories never
                // qualify. A miss moves on to the next directory.
                for name in &names {
                    let candidate = dir.join(name);
                    if candidate.is_file() {
                        return candidate.into_os_string();
                    }
                }
            }
        }

        exe.to_owned()
    }

    pub(crate) fn current_directory(&self) -> Option<Vec<u16>> {
        let home: Option<&OsStr> = self
            .get_env("USERPROFILE")
            .filter(|path| Path::new(path).is_dir());
        let cwd: Option<&OsStr> = self.cwd.as_deref().filter(|path| Path::new(path).is_dir());
        let dir: Option<&OsStr> = cwd.or(home);

        dir.map(|dir| {
            let mut wide = vec![];

            if Path::new(dir).is_relative() {
                if let Ok(ccwd) = std::env::current_dir() {
                    wide.extend(ccwd.join(dir).as_os_str().encode_wide());
                } else {
                    wide.extend(dir.encode_wide());
                }
            } else {
                wide.extend(dir.encode_wide());
            }

            wide.push(0);
            wide
        })
    }

    /// Constructs an environment block for this spawn attempt.
    /// Uses the current process environment as the base and then
    /// adds/replaces the environment that was specified via the
    /// `env` methods.
    pub(crate) fn environment_block(&self) -> Vec<u16> {
        // encode the environment as wide characters
        let mut block = vec![];

        for EnvEntry {
            source: _,
            preferred_key,
            value,
        } in self.envs.values()
        {
            block.extend(preferred_key.encode_wide());
            block.push(u16::from(b'='));
            block.extend(value.encode_wide());
            block.push(0);
        }
        // and a final terminator for CreateProcessW
        block.push(0);

        block
    }

    #[must_use]
    pub fn get_shell(&self) -> String {
        let exe: OsString = self
            .get_env("ComSpec")
            .unwrap_or_else(|| OsStr::new("cmd.exe"))
            .into();
        exe.into_string()
            .unwrap_or_else(|_| "%CompSpec%".to_string())
    }

    pub(crate) fn cmdline(&self) -> anyhow::Result<(Vec<u16>, Vec<u16>)> {
        let mut cmdline = Vec::<u16>::new();

        let exe: OsString = if self.is_default_prog() {
            self.get_env("ComSpec")
                .unwrap_or_else(|| OsStr::new("cmd.exe"))
                .into()
        } else {
            self.search_path(&self.args[0])
        };

        Self::append_quoted(&exe, &mut cmdline);

        // Ensure that we nul terminate the module name, otherwise we'll
        // ask CreateProcessW to start something random!
        let mut exe: Vec<u16> = exe.encode_wide().collect();
        exe.push(0);

        reject_nul_arguments(&self.args)?;
        for arg in self.args.iter().skip(1) {
            cmdline.push(u16::from(b' '));
            Self::append_quoted(arg, &mut cmdline);
        }
        // Ensure that the command line is nul terminated too!
        cmdline.push(0);
        Ok((exe, cmdline))
    }

    // Borrowed from https://github.com/hniksic/rust-subprocess/blob/873dfed165173e52907beb87118b2c0c05d8b8a1/src/popen.rs#L1117
    // which in turn was translated from ArgvQuote at http://tinyurl.com/zmgtnls
    fn append_quoted(arg: &OsStr, cmdline: &mut Vec<u16>) {
        if !arg.is_empty()
            && !arg.encode_wide().any(|c| {
                c == u16::from(b' ')
                    || c == u16::from(b'\t')
                    || c == u16::from(b'\n')
                    || c == u16::from(b'\x0b')
                    || c == u16::from(b'"')
            })
        {
            cmdline.extend(arg.encode_wide());
            return;
        }
        cmdline.push(u16::from(b'"'));

        let arg: Vec<_> = arg.encode_wide().collect();
        let mut i = 0;
        while i < arg.len() {
            let mut num_backslashes = 0;
            while i < arg.len() && arg[i] == u16::from(b'\\') {
                i += 1;
                num_backslashes += 1;
            }

            if i == arg.len() {
                for _ in 0..num_backslashes * 2 {
                    cmdline.push(u16::from(b'\\'));
                }
                break;
            } else if arg[i] == u16::from(b'"') {
                for _ in 0..=(num_backslashes * 2) {
                    cmdline.push(u16::from(b'\\'));
                }
                cmdline.push(arg[i]);
            } else {
                for _ in 0..num_backslashes {
                    cmdline.push(u16::from(b'\\'));
                }
                cmdline.push(arg[i]);
            }
            i += 1;
        }
        cmdline.push(u16::from(b'"'));
    }
}

#[cfg(unix)]
/// Returns true if the path begins with `./` or `../`
fn is_cwd_relative_path<P: AsRef<Path>>(p: P) -> bool {
    matches!(
        p.as_ref().components().next(),
        Some(Component::CurDir | Component::ParentDir)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_capture::capture;

    #[test]
    fn a_registry_variable_is_logged_by_name_and_not_by_value() {
        let marker = "marker-secret-value";
        for scope in [RegistryScope::System, RegistryScope::User] {
            let mut env = BTreeMap::new();
            let messages = capture(|| {
                insert_registry_variable(&mut env, scope, "Api_Token".into(), marker.into());
            });
            assert!(
                messages.iter().any(|message| message.contains("Api_Token")),
                "{scope:?}: {messages:?}"
            );
            assert!(
                messages.iter().all(|message| !message.contains(marker)),
                "{scope:?}: {messages:?}"
            );
            assert_eq!(
                env.get(&EnvEntry::map_key("Api_Token".into())),
                Some(&EnvEntry {
                    source: EnvSource::BaseEnv,
                    preferred_key: "Api_Token".into(),
                    value: marker.into(),
                }),
                "{scope:?}"
            );
        }
    }

    #[test]
    fn a_spawn_failure_names_the_program_the_directory_and_the_os_error() {
        let error = std::io::Error::from_raw_os_error(2);
        let message = spawn_failure_message(
            OsStr::new("tool-name"),
            Some(OsStr::new("work-dir")),
            &error,
        );
        assert!(
            message.starts_with("CreateProcessW `tool-name` in cwd `work-dir` failed: "),
            "{message}"
        );
        assert!(message.contains("os error 2"), "{message}");
    }

    #[test]
    fn a_spawn_failure_without_a_directory_names_none() {
        let error = std::io::Error::from_raw_os_error(2);
        let message = spawn_failure_message(OsStr::new("tool-name"), None, &error);
        assert!(
            message.starts_with("CreateProcessW `tool-name` failed: "),
            "{message}"
        );
        assert!(message.contains("os error 2"), "{message}");
    }

    #[test]
    fn an_argument_with_a_nul_is_rejected_by_index_and_not_quoted() {
        let args = ["tool", "fine", "marker-secret-value\0tail"].map(OsString::from);
        let message = format!("{:#}", reject_nul_arguments(&args).unwrap_err());
        assert!(message.contains("argument 2 "), "{message}");
        assert!(!message.contains("marker-secret-value"), "{message}");
    }

    #[test]
    fn arguments_without_a_nul_are_accepted() {
        let args = ["tool", "fine", ""].map(OsString::from);
        assert!(reject_nul_arguments(&args).is_ok());
    }

    // Starts nothing: the program does not exist.
    #[cfg(windows)]
    #[test]
    fn a_failed_spawn_reports_the_program_and_directory_and_not_the_arguments() {
        let program = "freminal-nonexistent-program-for-test";
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let pair = crate::native_pty_system()
            .openpty(crate::PtySize::default())
            .unwrap();
        // Before Windows 11 24H2, closing a pseudo console waits for its last
        // output to be read, and one that inherits the cursor waits for the
        // reply to its position request. Answer and read, so that dropping
        // `pair` cannot hang.
        let mut writer = pair.master.take_writer().unwrap();
        std::io::Write::write_all(&mut writer, b"\x1b[1;1R").unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        std::thread::spawn(move || std::io::copy(&mut reader, &mut std::io::sink()));

        let mut cmd = CommandBuilder::new(program);
        cmd.arg("--token=marker-secret-value").unwrap();
        cmd.cwd(dir.path());

        let mut error = None;
        let messages = capture(|| {
            error = pair
                .slave
                .spawn_command(cmd)
                .err()
                .map(|e| format!("{e:#}"));
        });
        let error = error.expect("a nonexistent program must fail to start");

        assert!(error.contains(program), "{error}");
        assert!(error.contains(&dir.path().display().to_string()), "{error}");
        assert!(!error.contains("marker-secret-value"), "{error}");
        assert!(
            messages.iter().any(|message| message.contains(program)),
            "{messages:?}"
        );
        assert!(
            messages
                .iter()
                .all(|message| !message.contains("marker-secret-value")),
            "an argument reached the log"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unusable_shell_variable_is_reported_without_its_value() {
        let unusable = "/nonexistent/marker-secret-value";
        let mut cmd = CommandBuilder::new("dummy");
        cmd.env("SHELL", unusable);
        let mut shell = String::new();
        let messages = capture(|| shell = cmd.get_shell());
        assert_ne!(shell, unusable);
        assert!(
            messages.iter().any(|message| message.contains("SHELL")),
            "{messages:?}"
        );
        assert!(
            messages
                .iter()
                .all(|message| !message.contains("marker-secret-value")),
            "{messages:?}"
        );
    }

    // Reads the real registry without writing to it. Every message must be
    // exactly a scope and the name of a variable, so nothing else can be in it.
    // Compared in lower case: a user setting replaces a system one whose name
    // may be cased differently. The failure texts print no message, since a
    // message that fails here may hold a secret.
    #[cfg(windows)]
    #[test]
    fn reading_the_registry_environment_logs_names_and_not_values() {
        let mut env = BTreeMap::new();
        let messages = capture(|| env = get_base_env());
        let allowed: std::collections::HashSet<String> = env
            .values()
            .flat_map(|entry| {
                let name = entry.preferred_key.to_string_lossy();
                [RegistryScope::System, RegistryScope::User]
                    .map(|scope| format!("TRACE adding {scope:?} env: {name:?}").to_lowercase())
            })
            .collect();
        assert!(!messages.is_empty(), "no registry variable was logged");
        assert!(
            messages
                .iter()
                .all(|message| allowed.contains(&message.to_lowercase())),
            "a message holds more than a scope and a variable name"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_cwd_relative() {
        assert!(is_cwd_relative_path("."));
        assert!(is_cwd_relative_path("./foo"));
        assert!(is_cwd_relative_path("../foo"));
        assert!(!is_cwd_relative_path("foo"));
        assert!(!is_cwd_relative_path("/foo"));
    }

    #[test]
    fn test_env() {
        let mut cmd = CommandBuilder::new("dummy");

        cmd.env("foo key", "foo value");
        cmd.env("bar key", "bar value");

        let iterated_envs = cmd.iter_extra_env_as_str().collect::<Vec<_>>();
        println!("iterated_envs: {iterated_envs:?}");
        assert_eq!(
            iterated_envs,
            vec![("bar key", "bar value"), ("foo key", "foo value")]
        );

        {
            let mut cmd = cmd.clone();
            cmd.env_remove("foo key");

            let iterated_envs = cmd.iter_extra_env_as_str().collect::<Vec<_>>();
            println!("iterated_envs: {iterated_envs:?}");
            assert_eq!(iterated_envs, vec![("bar key", "bar value")]);
        }

        {
            let mut cmd = cmd.clone();
            cmd.env_remove("bar key");

            let iterated_envs = cmd.iter_extra_env_as_str().collect::<Vec<_>>();
            println!("iterated_envs: {iterated_envs:?}");
            assert_eq!(iterated_envs, vec![("foo key", "foo value")]);
        }

        {
            let mut cmd = cmd.clone();
            cmd.env_clear();

            let iterated_envs = cmd.iter_extra_env_as_str().collect::<Vec<_>>();
            println!("iterated_envs: {iterated_envs:?}");
            assert_eq!(iterated_envs, Vec::<(&str, &str)>::new());
        }
    }

    /// The working directory `as_command` gives a builder that starts `/bin/sh`
    /// with the given `HOME` and requested directory.
    #[cfg(unix)]
    fn spawn_dir(home: &Path, cwd: Option<&Path>) -> Option<std::path::PathBuf> {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.env("HOME", home);
        if let Some(cwd) = cwd {
            cmd.cwd(cwd);
        }
        cmd.as_command()
            .unwrap()
            .get_current_dir()
            .map(Path::to_path_buf)
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_cwd_is_used() {
        let home = freminal_common::test_temp::tempdir().unwrap();
        let cwd = freminal_common::test_temp::tempdir().unwrap();
        assert_eq!(
            spawn_dir(home.path(), Some(cwd.path())).as_deref(),
            Some(cwd.path())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_cwd_falls_back_to_home() {
        let home = freminal_common::test_temp::tempdir().unwrap();
        let missing = home.path().join("missing");
        assert_eq!(
            spawn_dir(home.path(), Some(&missing)).as_deref(),
            Some(home.path())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_home_falls_back_to_the_root_directory() {
        let parent = freminal_common::test_temp::tempdir().unwrap();
        let missing_home = parent.path().join("homeless");
        assert_eq!(
            spawn_dir(&missing_home, None).as_deref(),
            Some(Path::new("/"))
        );
        assert_eq!(
            spawn_dir(&missing_home, Some(&parent.path().join("gone"))).as_deref(),
            Some(Path::new("/"))
        );
    }

    fn exts(pathext: &str) -> Vec<String> {
        pathext_extensions(OsStr::new(pathext))
    }

    #[test]
    fn pathext_skips_empty_entries() {
        assert_eq!(exts(".COM;;.EXE;.BAT;"), [".COM", ".EXE", ".BAT"]);
    }

    #[test]
    fn pathext_with_nothing_usable_is_empty() {
        assert_eq!(exts(""), Vec::<String>::new());
        assert_eq!(exts(";;"), Vec::<String>::new());
        assert_eq!(exts("."), Vec::<String>::new());
    }

    #[test]
    fn pathext_normalises_dots_and_whitespace() {
        assert_eq!(exts("EXE; .CMD "), [".EXE", ".CMD"]);
    }

    #[cfg(windows)]
    fn search_in(dir: &Path, pathext: &str, exe: &str) -> OsString {
        let mut cmd = CommandBuilder::new(exe);
        cmd.env("PATH", dir);
        cmd.env("PATHEXT", pathext);
        cmd.search_path(OsStr::new(exe))
    }

    fn tried(exe: &str, pathext: &str) -> Vec<String> {
        names_to_try(OsStr::new(exe), &exts(pathext))
            .into_iter()
            .map(|name| name.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_name_ending_in_a_pathext_entry_is_tried_only_as_written() {
        assert_eq!(tried("tool.exe", ".EXE"), ["tool.exe"]);
        assert_eq!(tried("grunt.CMD", ".COM;.exe;.cmd"), ["grunt.CMD"]);
    }

    #[test]
    fn a_name_without_one_is_tried_with_each_extension_then_as_written() {
        assert_eq!(
            tried("grunt", ".COM;.EXE;.BAT;.CMD"),
            ["grunt.COM", "grunt.EXE", "grunt.BAT", "grunt.CMD", "grunt"]
        );
        assert_eq!(
            tried("pip3.12", ".COM;.EXE"),
            ["pip3.12.COM", "pip3.12.EXE", "pip3.12"]
        );
    }

    #[cfg(windows)]
    fn search_in_dirs(dirs: &[&Path], pathext: &str, exe: &str) -> OsString {
        let mut cmd = CommandBuilder::new(exe);
        cmd.env("PATH", std::env::join_paths(dirs).unwrap());
        cmd.env("PATHEXT", pathext);
        cmd.search_path(OsStr::new(exe))
    }

    #[cfg(windows)]
    #[test]
    fn search_path_never_extends_a_name_that_ends_in_a_pathext_entry() {
        let first = freminal_common::test_temp::tempdir().unwrap();
        let second = freminal_common::test_temp::tempdir().unwrap();
        std::fs::write(first.path().join("tool.exe.exe"), "").unwrap();
        std::fs::write(second.path().join("tool.exe"), "").unwrap();
        let found = search_in_dirs(&[first.path(), second.path()], ".EXE", "tool.exe");
        assert_eq!(found, second.path().join("tool.exe").into_os_string());
    }

    #[cfg(windows)]
    #[test]
    fn search_path_prefers_an_extension_over_the_bare_name() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        std::fs::write(dir.path().join("grunt"), "").unwrap();
        std::fs::write(dir.path().join("grunt.cmd"), "").unwrap();
        let found = search_in(dir.path(), ".COM;.EXE;.BAT;.CMD", "grunt");
        assert_eq!(found, dir.path().join("grunt.CMD").into_os_string());
    }

    #[cfg(windows)]
    #[test]
    fn search_path_keeps_an_explicit_extension() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        std::fs::write(dir.path().join("grunt.cmd"), "").unwrap();
        std::fs::write(dir.path().join("grunt.cmd.exe"), "").unwrap();
        let found = search_in(dir.path(), ".COM;.EXE;.BAT;.CMD", "grunt.cmd");
        assert_eq!(found, dir.path().join("grunt.cmd").into_os_string());
    }

    #[cfg(windows)]
    #[test]
    fn search_path_appends_to_a_name_that_has_a_dot() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        std::fs::write(dir.path().join("pip3.12.exe"), "").unwrap();
        std::fs::write(dir.path().join("pip3.exe"), "").unwrap();
        let found = search_in(dir.path(), ".EXE", "pip3.12");
        assert_eq!(found, dir.path().join("pip3.12.EXE").into_os_string());
    }

    #[cfg(windows)]
    #[test]
    fn search_path_skips_directories() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("tool.EXE")).unwrap();
        std::fs::write(dir.path().join("tool"), "").unwrap();
        let found = search_in(dir.path(), ".EXE", "tool");
        assert_eq!(found, dir.path().join("tool").into_os_string());
    }

    #[cfg(windows)]
    #[test]
    fn search_path_survives_an_empty_pathext_entry() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        std::fs::write(dir.path().join("grunt.cmd"), "").unwrap();
        let found = search_in(dir.path(), ".COM;;.CMD", "grunt");
        assert_eq!(found, dir.path().join("grunt.CMD").into_os_string());
    }

    #[cfg(windows)]
    #[test]
    fn test_env_case_insensitive_override() {
        let mut cmd = CommandBuilder::new("dummy");
        cmd.env("Cargo_Pkg_Authors", "Not Wez");
        assert_eq!(
            cmd.get_env("cargo_pkg_authors"),
            Some(OsStr::new("Not Wez"))
        );

        cmd.env_remove("cARGO_pKG_aUTHORS");
        assert!(cmd.get_env("CARGO_PKG_AUTHORS").is_none());
    }

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn merge_path_keeps_launch_precedence() {
        let first = units(r"C:\Custom;C:\Windows\System32");
        let second = units(r"c:\windows\system32;C:\Tools;C:\CUSTOM;D:\Apps");
        assert_eq!(
            merge_path_units(Some(&first), &second),
            units(r"C:\Custom;C:\Windows\System32;C:\Tools;D:\Apps")
        );
    }

    #[test]
    fn merge_path_drops_duplicates_within_one_input() {
        assert_eq!(
            merge_path_units(None, &units(r"C:\System;c:\system;C:\User")),
            units(r"C:\System;C:\User")
        );
    }

    #[test]
    fn merge_path_without_inherited_uses_registry() {
        assert_eq!(
            merge_path_units(None, &units(r"C:\A;D:\B")),
            units(r"C:\A;D:\B")
        );
    }

    #[test]
    fn merge_path_empty_registry_keeps_inherited() {
        assert_eq!(
            merge_path_units(Some(&units(r"C:\Launch")), &[]),
            units(r"C:\Launch")
        );
    }

    #[test]
    fn merge_path_drops_empty_entries_and_trailing_separator() {
        assert_eq!(
            merge_path_units(Some(&units(r";C:\A;;")), &units(r"D:\B;;;")),
            units(r"C:\A;D:\B")
        );
    }

    #[test]
    fn merge_path_keeps_distinct_malformed_entries() {
        let mut first = units("C:");
        first.push(0xd800);
        let mut second = units("C:");
        second.push(0xd801);
        let expected = [first.clone(), vec![u16::from(b';')], second.clone()].concat();
        assert_eq!(merge_path_units(Some(&first), &second), expected);
    }

    #[test]
    fn merge_path_folds_ascii_case_of_malformed_entries() {
        let mut first = units("C:\\Dir");
        first.push(0xd800);
        let mut second = units("c:\\DIR");
        second.push(0xd800);
        assert_eq!(merge_path_units(Some(&first), &second), first);
    }

    #[test]
    fn merge_path_folds_non_ascii_case() {
        assert_eq!(
            merge_path_units(Some(&units(r"C:\Ärger")), &units(r"c:\ärger")),
            units(r"C:\Ärger")
        );
    }

    #[test]
    fn merge_path_keeps_a_semicolon_inside_quotes() {
        let first = units(r#""C:\A;X";"C:\B;X""#);
        assert_eq!(merge_path_units(Some(&first), &[]), first);
        assert_eq!(
            merge_path_units(Some(&units(r#""C:\A;X""#)), &units(r#""C:\B;X""#)),
            first
        );
        // Both halves of a quoted entry are not mistaken for entries of
        // their own: `X"` would otherwise be a duplicate of itself.
        assert_eq!(
            merge_path_units(None, &units(r#""C:\A;X";"C:\B;X";D:\Z"#)),
            units(r#""C:\A;X";"C:\B;X";D:\Z"#)
        );
    }

    #[test]
    fn merge_path_compares_entries_without_their_quotes() {
        // A directory is emitted the way `std::env::join_paths` writes it:
        // quotes only when it contains `;`. So `"C:\Tools"` comes out bare,
        // and the first-seen casing is still the one kept.
        assert_eq!(
            merge_path_units(Some(&units(r#""C:\Tools""#)), &units(r"C:\Tools")),
            units(r"C:\Tools")
        );
        assert_eq!(
            merge_path_units(Some(&units(r"C:\Tools")), &units(r#""c:\tools""#)),
            units(r"C:\Tools")
        );
    }

    #[test]
    fn merge_path_drops_an_entry_that_is_only_quotes() {
        assert_eq!(
            merge_path_units(Some(&units(r#"C:\A;"";""#)), &units(r"D:\B")),
            units(r"C:\A;D:\B")
        );
    }

    /// The directories `std::env::split_paths` reads from a search path on
    /// Windows: split with the crate's splitter, quotes removed, empty ones
    /// dropped.
    fn read_dirs(value: &[u16]) -> Vec<Vec<u16>> {
        let quote = u16::from(b'"');
        split_path_units(value)
            .into_iter()
            .map(|entry| {
                entry
                    .iter()
                    .copied()
                    .filter(|unit| *unit != quote)
                    .collect::<Vec<u16>>()
            })
            .filter(|dir| !dir.is_empty())
            .collect()
    }

    /// The directories of `first` then `second`, each read on its own, without
    /// repeats. The inputs have no case-only duplicates.
    fn expected_dirs(first: &str, second: &str) -> Vec<Vec<u16>> {
        let mut dirs: Vec<Vec<u16>> = Vec::new();
        for dir in read_dirs(&units(first))
            .into_iter()
            .chain(read_dirs(&units(second)))
        {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        dirs
    }

    #[test]
    fn merged_path_reads_back_as_the_deduplicated_input_directories() {
        let cases = [
            // An inherited quote that never closes ends with its own string.
            (r#""C:\Tools"#, r"D:\Apps"),
            // A quote that opens and closes in the middle of an entry.
            (r#"C:\ab"c;de"f"#, r"D:\Apps"),
            (r#""C:\A;X";"C:\B;X""#, r"E:\Z"),
            (r#""C:\A;X""#, r#""C:\B;X";"C:\A;X""#),
            (r"C:\One;C:\Two;;C:\One", r"C:\Two;C:\Three"),
            (r#"C:\A;"";"#, r#"D:\B;"C:\A""#),
        ];
        for (first, second) in cases {
            let merged = merge_path_units(Some(&units(first)), &units(second));
            assert_eq!(
                read_dirs(&merged),
                expected_dirs(first, second),
                "merging {first:?} with {second:?} gave {:?}",
                String::from_utf16_lossy(&merged)
            );
        }
    }

    #[test]
    fn an_unterminated_quote_does_not_swallow_the_next_input() {
        let merged = merge_path_units(Some(&units(r#""C:\Tools"#)), &units(r"D:\Apps"));
        assert_eq!(merged, units(r"C:\Tools;D:\Apps"));
    }

    #[test]
    fn only_a_directory_with_a_semicolon_is_quoted() {
        let merged = merge_path_units(Some(&units(r#"C:\ab"c;de"f;"D:\Plain""#)), &[]);
        assert_eq!(merged, units(r#""C:\abc;def";D:\Plain"#));
    }

    #[cfg(windows)]
    #[test]
    fn an_unterminated_quote_stays_two_directories_for_split_paths() {
        use std::os::windows::ffi::OsStringExt;
        let merged = merge_path_units(Some(&units(r#""C:\Tools"#)), &units(r"D:\Apps"));
        let value = OsString::from_wide(&merged);
        let dirs: Vec<_> = std::env::split_paths(&value).collect();
        assert_eq!(
            dirs,
            [
                std::path::PathBuf::from(r"C:\Tools"),
                std::path::PathBuf::from(r"D:\Apps")
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn merged_path_splits_back_into_the_same_directories() {
        use std::os::windows::ffi::OsStringExt;
        let merged = merge_path_units(None, &units(r#""C:\A;X";"C:\B;X""#));
        let value = OsString::from_wide(&merged);
        let dirs: Vec<_> = std::env::split_paths(&value).collect();
        assert_eq!(
            dirs,
            [
                std::path::PathBuf::from(r"C:\A;X"),
                std::path::PathBuf::from(r"C:\B;X")
            ]
        );
    }

    fn has_ext(exe: &str, pathext: &str) -> bool {
        has_pathext_extension(OsStr::new(exe), &exts(pathext))
    }

    #[test]
    fn a_name_ending_in_a_pathext_entry_has_an_extension() {
        assert!(has_ext("tool.exe", ".COM;.EXE"));
        assert!(has_ext("grunt.CMD", ".com;.cmd"));
        assert!(has_ext(r"C:\tools\grunt.cmd", ".CMD"));
    }

    #[test]
    fn a_name_without_a_pathext_extension_is_not_one() {
        assert!(!has_ext("pip3.12", ".COM;.EXE"));
        assert!(!has_ext("grunt", ".COM;.EXE;.CMD"));
        assert!(!has_ext("tool.exe", ""));
        assert!(!has_ext(".exe", ".EXE"));
        assert!(!has_ext("tool.", ".EXE"));
    }

    #[test]
    fn only_the_final_extension_counts() {
        assert!(has_ext("grunt.cmd.exe", ".EXE"));
        assert!(!has_ext("grunt.cmd.exe", ".CMD"));
    }

    #[test]
    fn controlling_tty_defaults_to_acquire_and_can_be_skipped() {
        let mut cmd = CommandBuilder::new("dummy");
        assert_eq!(cmd.get_controlling_tty(), ControllingTty::Acquire);
        cmd.set_controlling_tty(ControllingTty::Skip);
        assert_eq!(cmd.get_controlling_tty(), ControllingTty::Skip);
    }
}

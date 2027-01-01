//! Recording-only Explorer COM fixture, compiled inside a private test directory.
//! Captures argv.bin as a u32 count followed by u32-length UTF-8 strings, and
//! stdin.bin as the unmodified stdin bytes. Neither file is published until its
//! complete contents have been written. This executable is never distributed.

use std::{
    env,
    error::Error,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
};

const MAX_BYTES: usize = 16 * 1024 * 1024;

fn encode_arguments(arguments: &[String]) -> io::Result<Vec<u8>> {
    let count = u32::try_from(arguments.len()).map_err(io::Error::other)?;
    let mut bytes = count.to_le_bytes().to_vec();
    for argument in arguments {
        let length = u32::try_from(argument.len()).map_err(io::Error::other)?;
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(argument.as_bytes());
    }
    Ok(bytes)
}

fn publish(directory: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let destination = directory.join(name);
    if destination.try_exists()? {
        return Err(io::Error::other("capture already exists"));
    }
    let temporary = directory.join(format!("{name}.pending"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    file.write_all(bytes)?;
    drop(file);
    fs::rename(temporary, destination)
}

#[cfg(windows)]
fn pipe_capacity(input: &io::Stdin) -> io::Result<usize> {
    use std::{ffi::c_void, os::windows::io::AsRawHandle, ptr};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetNamedPipeInfo(
            pipe: *mut c_void,
            flags: *mut u32,
            output_size: *mut u32,
            input_size: *mut u32,
            max_instances: *mut u32,
        ) -> i32;
    }

    let mut output_size = 0;
    let mut input_size = 0;
    let result = unsafe {
        GetNamedPipeInfo(
            input.as_raw_handle(),
            ptr::null_mut(),
            &mut output_size,
            &mut input_size,
            ptr::null_mut(),
        )
    };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    let capacity = output_size.max(input_size) as usize;
    if capacity == 0 {
        return Err(io::Error::other("pipe capacity is unavailable"));
    }
    Ok(capacity)
}

#[cfg(not(windows))]
fn pipe_capacity(_input: &io::Stdin) -> io::Result<usize> {
    Err(io::Error::other("pipe capacity check requires Windows"))
}

fn record() -> Result<(), Box<dyn Error>> {
    let executable = env::current_exe()?;
    let directory = executable
        .parent()
        .ok_or_else(|| io::Error::other("fixture has no parent directory"))?;
    // Count every start, including a second receiver which loses the publish
    // race or exits before reading a complete frame.
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("invocations.bin"))?
        .write_all(&std::process::id().to_le_bytes())?;
    let arguments = env::args_os()
        .map(|argument| {
            argument
                .into_string()
                .map_err(|_| io::Error::other("non-Unicode argument"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let input = io::stdin();
    let stress = env::var_os("TABA_EXPLORER_PIPE_STRESS").is_some();
    let capacity = if stress { pipe_capacity(&input)? } else { 0 };
    if stress {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let mut bytes = Vec::new();
    input.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES || (stress && bytes.len() <= capacity) {
        return Err(
            io::Error::other("stdin does not satisfy the size or pipe stress bounds").into(),
        );
    }
    publish(directory, "argv.bin", &encode_arguments(&arguments)?)?;
    publish(directory, "stdin.bin", &bytes)?;
    if env::var_os("TABA_EXPLORER_OBSERVE").is_some() {
        // Keep the receiver and any native console host alive while the
        // verifier checks the Windows job's process IDs and images.
        let release = directory.join("observed");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !release.try_exists()? {
            if std::time::Instant::now() >= deadline {
                return Err(io::Error::other("receiver observation timed out").into());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        publish(directory, "finished", b"ok")?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match record() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Explorer receiver fixture failed {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::encode_arguments;

    #[test]
    fn records_exact_utf8_byte_lengths_without_expansion() {
        let arguments = vec!["--gui".to_owned(), "- 空格 🦀 %PATH%".to_owned()];
        let encoded = encode_arguments(&arguments).unwrap();
        let mut expected = 2u32.to_le_bytes().to_vec();
        for argument in &arguments {
            expected.extend_from_slice(&(argument.len() as u32).to_le_bytes());
            expected.extend_from_slice(argument.as_bytes());
        }
        assert_eq!(encoded, expected);
    }

    #[test]
    fn records_empty_arguments() {
        assert_eq!(
            encode_arguments(&[String::new()]).unwrap(),
            [1, 0, 0, 0, 0, 0, 0, 0]
        );
    }
}

use rustix::{
    fs::{Mode, OFlags, mkdirat, open, openat},
    io::Errno,
};
use serde::Serialize;
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::{Component, Path, PathBuf},
};

pub fn workspace_root() -> Result<PathBuf, &'static str> {
    let cwd = std::env::current_dir()
        .map_err(|_| "working_directory")?
        .canonicalize()
        .map_err(|_| "working_directory")?;
    let rust_root = cwd
        .ancestors()
        .find(|ancestor| ancestor.ends_with(Path::new("app/rust")))
        .ok_or("working_directory")?;
    rust_root
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or("working_directory")
}

fn absolute_normalized(path: &Path) -> Result<PathBuf, &'static str> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| "working_directory")?
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err("unsafe_output");
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Ok(normalized)
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), &'static str> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|_| "output_encode")?;
    write_contained(path, |writer| {
        writer.write_all(&bytes).map_err(|_| "output_write")
    })
}

pub fn safe_output(root: &Path, relative: &str, bytes: &[u8]) -> Result<(), &'static str> {
    let relative = safe_relative(relative)?;
    let absolute_root = absolute_normalized(root)?;
    write_contained(&absolute_root.join(relative), |writer| {
        writer.write_all(bytes).map_err(|_| "output_write")
    })
}

pub fn safe_output_with(
    root: &Path,
    relative: &str,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let relative = safe_relative(relative)?;
    let absolute_root = absolute_normalized(root)?;
    write_contained(&absolute_root.join(relative), write)
}

fn safe_relative(relative: &str) -> Result<&Path, &'static str> {
    let relative = Path::new(relative);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("unsafe_output");
    }
    Ok(relative)
}

fn write_contained(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let workspace = workspace_root()?;
    let absolute = absolute_normalized(path)?;
    let relative = absolute
        .strip_prefix(&workspace)
        .map_err(|_| "unsafe_output")?;
    let components = relative
        .components()
        .map(|component| match component {
            Component::Normal(value) => Ok(value),
            _ => Err("unsafe_output"),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (file_name, directories) = components.split_last().ok_or("unsafe_output")?;
    let mut directory = open(
        &workspace,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map_err(|_| "unsafe_output")?;
    for component in directories {
        let next = match openat(
            &directory,
            *component,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
            Mode::empty(),
        ) {
            Ok(next) => next,
            Err(Errno::NOENT) => {
                match mkdirat(&directory, *component, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(_) => return Err("output_write"),
                }
                openat(
                    &directory,
                    *component,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
                    Mode::empty(),
                )
                .map_err(|_| "unsafe_output")?
            }
            Err(_) => return Err("unsafe_output"),
        };
        directory = next;
    }
    let output = openat(
        &directory,
        *file_name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|_| "unsafe_output")?;
    let mut writer = BufWriter::new(File::from(output));
    write(&mut writer)?;
    writer.flush().map_err(|_| "output_write")
}

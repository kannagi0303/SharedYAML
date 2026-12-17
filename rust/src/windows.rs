//! Windows snapshot handles, and same-volume replacement.
use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr,
};

use windows_sys::Win32::{
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_ID_INFO, FILE_RENAME_INFO, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FileDispositionInfo, FileIdInfo, FileRenameInfo, FileRenameInfoEx,
        GetFileInformationByHandle, GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
        SetFileInformationByHandle,
    },
    System::WindowsProgramming::{
        FILE_RENAME_FLAG_POSIX_SEMANTICS, FILE_RENAME_FLAG_REPLACE_IF_EXISTS,
    },
};

pub(super) fn file_identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    let mut identity = FILE_ID_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            ptr::from_mut(&mut identity).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        let error = io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(1 | 50 | 87)) {
            return Err(error);
        }
        // FAT drivers may only expose the legacy 64-bit file index.
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        return Ok((
            info.dwVolumeSerialNumber.into(),
            u128::from(index).to_le_bytes(),
        ));
    }
    Ok((identity.VolumeSerialNumber, identity.FileId.Identifier))
}

/// Exclude active in-place writers while reading. Delete sharing lets a
/// compatible atomic replacement proceed while a reader holds the old data.
pub(super) fn open_snapshot(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

pub(super) fn create_stage(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_GENERIC_WRITE | DELETE)
        .share_mode(FILE_SHARE_READ)
        .create_new(true)
        .open(path)
}

/// The writer must be closed before publication so snapshot readers can open
/// the renamed document. This handle denies writes and allows read/delete sharing.
pub(super) fn stage_for_rename(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// Mark only the file represented by this handle for removal on close.
pub(super) fn discard_stage(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    let removed = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            ptr::from_ref(&disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if removed == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn replace_snapshot(
    source: &File,
    destination: &Path,
    current: Option<File>,
) -> io::Result<()> {
    let mut flags = 0;
    if unsafe {
        GetVolumeInformationByHandleW(
            source.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut flags,
            ptr::null_mut(),
            0,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let posix = flags & 0x400 != 0; // FILE_SUPPORTS_POSIX_UNLINK_RENAME
    let exists = current.is_some();
    // Classic rename requires a closed destination, including our own snapshot.
    if !posix {
        drop(current);
    }

    let name: Vec<u16> = destination.as_os_str().encode_wide().collect();
    let name_bytes = name.len() * size_of::<u16>();
    let size = size_of::<FILE_RENAME_INFO>()
        .max(std::mem::offset_of!(FILE_RENAME_INFO, FileName) + name_bytes + size_of::<u16>());
    let size_bytes = u32::try_from(size).map_err(io::Error::other)?;
    // A zeroed, pointer-aligned buffer holds the header and the full UTF-16
    // filename, including the terminator beyond the byte count in the header.
    let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    let replaced = unsafe {
        if exists {
            (*info).Anonymous.Flags = FILE_RENAME_FLAG_REPLACE_IF_EXISTS
                | if posix {
                    FILE_RENAME_FLAG_POSIX_SEMANTICS
                } else {
                    0
                };
        }
        (*info).FileNameLength = name_bytes as u32;
        let filename = ptr::addr_of_mut!((*info).FileName).cast::<u16>();
        ptr::copy_nonoverlapping(name.as_ptr(), filename, name.len());
        SetFileInformationByHandle(
            source.as_raw_handle(),
            if posix {
                FileRenameInfoEx
            } else {
                FileRenameInfo
            },
            info.cast(),
            size_bytes,
        )
    };
    if replaced == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

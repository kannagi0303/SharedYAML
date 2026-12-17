using System.Buffers.Binary;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace SharedYaml;

internal static class WindowsFiles
{
    private const uint GenericRead = 0x80000000;
    private const uint GenericWrite = 0x40000000;
    private const uint Delete = 0x10000;
    private const uint OpenExisting = 3;
    private const uint CreateNew = 1;
    private const uint BackupSemantics = 0x02000000;
    private const uint OpenReparsePoint = 0x00200000;
    private const uint ReadDeleteSharing = (uint)(FileShare.Read | FileShare.Delete);
    private const int FileDispositionInfo = 4;
    private const int FileIdInfo = 18;
    private const int FileRenameInfo = 3;
    private const int FileRenameInfoEx = 22;

    internal readonly record struct Identity(ulong Volume, Guid Id);

    internal static SafeFileHandle OpenDirectory(string path)
    {
        var handle = CreateFile(path, 0, (uint)(FileShare.ReadWrite | FileShare.Delete), IntPtr.Zero,
            OpenExisting, BackupSemantics, IntPtr.Zero);
        EnsureOpen(handle, path);
        return handle;
    }

    internal static SafeFileHandle? OpenSnapshot(string path) =>
        OpenRegular(path, GenericRead, ReadDeleteSharing, OpenExisting);

    internal static SafeFileHandle? OpenStage(string path) =>
        OpenRegular(path, GenericRead | Delete, ReadDeleteSharing, OpenExisting);

    internal static SafeFileHandle CreateStage(string path) =>
        OpenRegular(path, GenericWrite | Delete, (uint)FileShare.Read, CreateNew)!;

    private static SafeFileHandle? OpenRegular(string path, uint access, uint share, uint mode)
    {
        var handle = CreateFile(path, access, share, IntPtr.Zero, mode, OpenReparsePoint, IntPtr.Zero);
        if (handle.IsInvalid && mode == OpenExisting && Marshal.GetLastPInvokeError() == 2)
        {
            handle.Dispose();
            return null;
        }
        EnsureOpen(handle, path);
        try
        {
            VerifyRegular(handle, path);
            return handle;
        }
        catch
        {
            handle.Dispose();
            throw;
        }
    }

    internal static string ResolvedPath(SafeFileHandle handle)
    {
        var buffer = new StringBuilder(512);
        while (true)
        {
            var count = GetFinalPathNameByHandle(handle, buffer, (uint)buffer.Capacity, 0);
            if (count == 0)
                throw Failure("Resolve file path");
            if (count < buffer.Capacity)
                return buffer.ToString();
            buffer.EnsureCapacity(checked((int)count + 1));
        }
    }

    internal static unsafe Identity ReadIdentity(SafeFileHandle handle)
    {
        Span<byte> buffer = stackalloc byte[24];
        fixed (byte* data = buffer)
        {
            if (!GetFileInformationByHandleEx(handle, FileIdInfo, data, (uint)buffer.Length))
            {
                if (Marshal.GetLastPInvokeError() is not (1 or 50 or 87)) throw Failure("Read file identity");
                if (!GetFileInformationByHandle(handle, out var info)) throw Failure("Read legacy file identity");
                buffer.Clear();
                BinaryPrimitives.WriteUInt64LittleEndian(buffer, info.Volume);
                BinaryPrimitives.WriteUInt64LittleEndian(buffer[8..], ((ulong)info.High << 32) | info.Low);
            }
        }
        return new Identity(BinaryPrimitives.ReadUInt64LittleEndian(buffer), new Guid(buffer[8..]));
    }

    private static void VerifyRegular(SafeFileHandle handle, string path)
    {
        // FAT32 and exFAT reject FileAttributeTagInfo. Only the attribute bits are needed.
        if (!GetFileInformationByHandle(handle, out var info))
            throw Failure($"Read file attributes for {path}");
        const FileAttributes unsupported = FileAttributes.Directory | FileAttributes.ReparsePoint;
        if ((info.Attributes & unsupported) != 0)
            throw new IOException($"Expected a regular file without reparse points: {path}");
    }

    internal static unsafe void Rename(SafeFileHandle stage, string path, SafeFileHandle? current)
    {
        if (!GetVolumeInformationByHandleW(stage, IntPtr.Zero, 0, IntPtr.Zero, IntPtr.Zero, out uint flags, IntPtr.Zero, 0))
            throw Failure("Read volume capabilities");
        bool posix = (flags & 0x400) != 0; // FILE_SUPPORTS_POSIX_UNLINK_RENAME
        if (!posix) current?.Dispose(); // Classic rename requires a closed destination.
        int lengthOffset = IntPtr.Size * 2;
        int nameOffset = lengthOffset + sizeof(uint);
        var name = Encoding.Unicode.GetBytes(path);
        var buffer = new byte[Math.Max(IntPtr.Size == 8 ? 24 : 16, nameOffset + name.Length + sizeof(char))];
        BinaryPrimitives.WriteUInt32LittleEndian(buffer, current is null ? 0u : posix ? 3u : 1u);
        BinaryPrimitives.WriteUInt32LittleEndian(buffer.AsSpan(lengthOffset), (uint)name.Length);
        name.CopyTo(buffer, nameOffset);
        fixed (byte* data = buffer)
        {
            if (!SetFileInformationByHandle(stage, posix ? FileRenameInfoEx : FileRenameInfo, data, (uint)buffer.Length))
                throw Failure($"Replace {path}");
        }
    }

    internal static unsafe void Discard(SafeFileHandle handle)
    {
        int delete = 1;
        if (!SetFileInformationByHandle(handle, FileDispositionInfo, &delete, sizeof(int)))
            throw Failure("Remove transaction stage");
    }

    internal static void TryDiscard(SafeFileHandle handle)
    {
        try { Discard(handle); }
        catch (IOException) { }
    }

    private static void EnsureOpen(SafeFileHandle handle, string path)
    {
        if (!handle.IsInvalid)
            return;
        var error = Failure($"Open {path}");
        handle.Dispose();
        throw error;
    }

    private static IOException Failure(string operation)
    {
        var cause = new Win32Exception(Marshal.GetLastPInvokeError());
        return new IOException($"{operation}: {cause.Message}", cause);
    }

    // BY_HANDLE_FILE_INFORMATION
    [StructLayout(LayoutKind.Explicit, Size = 52)]
    private struct LegacyInfo
    {
        [FieldOffset(0)] public FileAttributes Attributes;
        [FieldOffset(28)] public uint Volume;
        [FieldOffset(44)] public uint High;
        [FieldOffset(48)] public uint Low;
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetFileInformationByHandle(SafeFileHandle file, out LegacyInfo info);

    [DllImport("kernel32.dll", SetLastError = true, ExactSpelling = true)]
    private static extern bool GetVolumeInformationByHandleW(SafeFileHandle file, IntPtr name, uint length,
        IntPtr serial, IntPtr maxComponent, out uint flags, IntPtr fileSystem, uint size);

    [DllImport("kernel32.dll", EntryPoint = "CreateFileW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeFileHandle CreateFile(string path, uint access, uint share, IntPtr security,
        uint mode, uint flags, IntPtr template);

    [DllImport("kernel32.dll", EntryPoint = "GetFinalPathNameByHandleW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern uint GetFinalPathNameByHandle(SafeFileHandle handle, StringBuilder path, uint length, uint flags);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern unsafe bool GetFileInformationByHandleEx(SafeFileHandle handle, int kind, void* data, uint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern unsafe bool SetFileInformationByHandle(SafeFileHandle handle, int kind, void* data, uint size);
}

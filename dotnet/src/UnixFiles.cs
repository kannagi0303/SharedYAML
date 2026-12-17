using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace SharedYaml;

[System.Runtime.Versioning.UnsupportedOSPlatform("windows")]
internal static class UnixFiles
{
    // Use native open so FileStream sharing flags cannot take an implicit flock.
    private static SafeFileHandle? Open(string path, bool writer)
    {
        bool mac = OperatingSystem.IsMacOS();
        // O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK, plus O_RDWR for the lock.
        int flags = mac ? 0x1000104 : 0xA0800;
        if (writer) flags |= 2;
        int fd = open(path, flags);
        if (writer && fd < 0 && Marshal.GetLastPInvokeError() == 2)
        {
            // Let the runtime supply the variadic create mode (macOS ARM64 ABI).
            try
            {
                using var created = File.OpenHandle(path, FileMode.CreateNew, FileAccess.ReadWrite, FileShare.ReadWrite);
            }
            catch (IOException) when (File.Exists(path)) { }
            fd = open(path, flags);
        }
        if (fd < 0)
        {
            if (!writer && Marshal.GetLastPInvokeError() == 2) return null;
            throw Failure("Open YAML file");
        }
        var handle = new SafeFileHandle((IntPtr)fd, true);
        try
        {
            if ((File.GetAttributes(path) & (FileAttributes.Directory | FileAttributes.ReparsePoint)) != 0
                || lseek(handle, 0, 1) < 0)
                throw new IOException("Expected a regular file.");
            return handle;
        }
        catch
        {
            handle.Dispose();
            throw;
        }
    }

    internal static SafeFileHandle OpenLock(string path) => Open(path, true)!;
    internal static SafeFileHandle? OpenSnapshot(string path) => Open(path, false);

    internal static void Publish(string path, byte[]? baseline, byte[] proposed, Func<byte[]?> read)
    {
        string stage = Path.Combine(Path.GetDirectoryName(path)!, $".shared-yaml-{Guid.NewGuid():N}.pending");
        using var output = new FileStream(stage, new FileStreamOptions
        {
            Mode = FileMode.CreateNew, Access = FileAccess.Write, Share = FileShare.Read,
            UnixCreateMode = UnixFileMode.UserRead | UnixFileMode.UserWrite
        });
        bool renamed = false;
        try
        {
            output.Write(proposed);
            output.Flush(true);
            if (!File.ReadAllBytes(stage).AsSpan().SequenceEqual(proposed))
                throw new IOException("Transaction stage changed.");
            var current = read();
            if ((current is null) != (baseline is null) || !current.AsSpan().SequenceEqual(baseline))
                throw new YamlConflictException();
            if (baseline is null)
            {
                // link creates the destination atomically only when absent.
                if (link(stage, path) == 0) return;
                if (Marshal.GetLastPInvokeError() == 17) throw new YamlConflictException();
                throw Failure("Create YAML file");
            }
            if (rename(stage, path) != 0) throw Failure("Replace YAML file");
            renamed = true;
        }
        finally
        {
            if (!renamed)
            {
                try { File.Delete(stage); }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
        }
    }

    private static IOException Failure(string message) =>
        new(message, new Win32Exception(Marshal.GetLastPInvokeError()));

    [DllImport("libc", SetLastError = true)]
    private static extern int open(string path, int flags);
    [DllImport("libc", SetLastError = true)]
    private static extern long lseek(SafeFileHandle file, long offset, int origin);
    [DllImport("libc", SetLastError = true)]
    private static extern int link(string source, string target);
    [DllImport("libc", SetLastError = true)]
    private static extern int rename(string source, string target);
}

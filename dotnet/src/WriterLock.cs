using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace SharedYaml;

internal static class WriterLock
{
    internal const string Name = ".shared-yaml.lock";

    internal static SafeFileHandle? Acquire(string path, int timeout, CancellationToken stop)
    {
        long start = Stopwatch.GetTimestamp();
        var handle = OperatingSystem.IsWindows() ? WindowsFiles.OpenLock(path) : UnixFiles.OpenLock(path);
        try
        {
            if (RandomAccess.GetLength(handle) != 0)
                throw new IOException("Expected an empty SharedYAML lock file.");
            while (true)
            {
                stop.ThrowIfCancellationRequested();
                if (timeout > 0 && Stopwatch.GetElapsedTime(start).TotalMilliseconds >= timeout) break;
                if (TryAcquire(handle))
                {
                    stop.ThrowIfCancellationRequested();
                    if (timeout > 0 && Stopwatch.GetElapsedTime(start).TotalMilliseconds >= timeout) break;
                    return handle;
                }
                if (timeout == 0) break;
                int delay = timeout < 0 ? 15 : Math.Min(15, timeout - (int)Stopwatch.GetElapsedTime(start).TotalMilliseconds);
                if (delay <= 0) break;
                stop.WaitHandle.WaitOne(delay);
            }
        }
        catch
        {
            handle.Dispose();
            throw;
        }
        handle.Dispose();
        return null;
    }

    private static bool TryAcquire(SafeFileHandle handle)
    {
        if (OperatingSystem.IsWindows())
        {
            NativeOverlapped offset = default;
            // Exclusive, fail immediately. Overlap Rust File::lock at offset zero.
            if (LockFileEx(handle, 3, 0, uint.MaxValue, uint.MaxValue, ref offset)) return true;
            if (Marshal.GetLastPInvokeError() == 33) return false;
        }
        else
        {
            if (flock(handle, 2 | 4) == 0) return true; // LOCK_EX | LOCK_NB
            if (Marshal.GetLastPInvokeError() == (OperatingSystem.IsMacOS() ? 35 : 11)) return false;
        }
        throw new IOException("Could not acquire the writer lock.", new Win32Exception(Marshal.GetLastPInvokeError()));
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool LockFileEx(SafeFileHandle file, uint flags, uint reserved,
        uint low, uint high, ref NativeOverlapped offset);

    [DllImport("libc", SetLastError = true)]
    private static extern int flock(SafeFileHandle handle, int operation);
}

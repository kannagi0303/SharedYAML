using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace SharedYaml;

internal static class WriterLock
{
    private sealed class OwnedMutex(Mutex mutex) : IDisposable
    {
        public void Dispose()
        {
            try { mutex.ReleaseMutex(); }
            finally { mutex.Dispose(); }
        }
    }

    private static IDisposable? AcquireWindows(string path, int timeout, CancellationToken stop, long start)
    {
        using var directory = WindowsFiles.OpenDirectory(path);
        var id = WindowsFiles.ReadIdentity(directory);
        var key = $"{id.Volume:x16}{Convert.ToHexString(id.Id.ToByteArray()).ToLowerInvariant()}";
        var mutex = new Mutex(false, $@"Global\shared-yaml.local.{key}.writer");
        bool acquired = false, transferred = false;
        try
        {
            int wait = timeout <= 0 ? timeout : Math.Max(0, timeout - (int)Stopwatch.GetElapsedTime(start).TotalMilliseconds);
            try
            {
                acquired = stop.CanBeCanceled
                    ? WaitHandle.WaitAny([stop.WaitHandle, mutex], wait) == 1
                    : mutex.WaitOne(wait);
            }
            catch (AbandonedMutexException) { acquired = true; }
            stop.ThrowIfCancellationRequested();
            if (!acquired || (timeout > 0 && Stopwatch.GetElapsedTime(start).TotalMilliseconds >= timeout))
                return null;
            var owner = new OwnedMutex(mutex);
            transferred = true;
            return owner;
        }
        finally
        {
            if (!transferred)
            {
                if (acquired) mutex.ReleaseMutex();
                mutex.Dispose();
            }
        }
    }

    internal static IDisposable? Acquire(string path, int timeout, CancellationToken stop)
    {
        long start = Stopwatch.GetTimestamp();
        if (OperatingSystem.IsWindows()) return AcquireWindows(path, timeout, stop, start);
        var handle = UnixFiles.OpenDirectory(path);
        try
        {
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
        if (flock(handle, 2 | 4) == 0) return true; // LOCK_EX | LOCK_NB
        if (Marshal.GetLastPInvokeError() == (OperatingSystem.IsMacOS() ? 35 : 11)) return false;
        throw new IOException("Could not acquire the writer lock.", new Win32Exception(Marshal.GetLastPInvokeError()));
    }

    [DllImport("libc", SetLastError = true)]
    private static extern int flock(SafeFileHandle handle, int operation);
}

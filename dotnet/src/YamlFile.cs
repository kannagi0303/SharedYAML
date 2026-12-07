using System.ComponentModel;
using System.Text;
using Microsoft.Win32.SafeHandles;
using YamlDotNet.RepresentationModel;

namespace SharedYaml;

/// <summary>A shared YAML document in an existing Windows directory.</summary>
public sealed partial class YamlFile
{
    private static readonly UTF8Encoding Utf8 = new(false, true);
    [ThreadStatic] private static bool inTransaction;
    private readonly string path;
    private readonly string stagePath;
    private readonly string mutexName;

    private YamlFile(string path, string directory, WindowsFiles.Identity identity)
    {
        this.path = path;
        stagePath = Path.Combine(directory, ".shared-yaml-v3.pending");
        mutexName = $@"Global\shared-yaml.v3.{identity.Key}.writer";
    }

    /// <summary>Open a file by path. A missing file is created on the first write.</summary>
    public static YamlFile Open(string path)
    {
        ArgumentException.ThrowIfNullOrEmpty(path);
        if (!OperatingSystem.IsWindows())
            throw new PlatformNotSupportedException("SharedYAML supports Windows only.");
        VerifyName(Path.GetFileName(path));
        string fullPath = Path.GetFullPath(path);
        using var directory = WindowsFiles.OpenDirectory(Path.GetDirectoryName(fullPath)!);
        string parent = WindowsFiles.ResolvedPath(directory);
        string target = Path.Combine(parent, Path.GetFileName(fullPath));
        using var existing = WindowsFiles.OpenSnapshot(target);
        if (existing is not null)
            target = WindowsFiles.ResolvedPath(existing);
        VerifyName(Path.GetFileName(target));
        return new YamlFile(target, parent, WindowsFiles.ReadIdentity(directory));
    }

    /// <summary>Read the exact UTF-8 text, or null for a missing file.</summary>
    public string? ReadText() => Decode(ReadBytes());

    /// <summary>Parse the current YAML document, or return null for a missing file.</summary>
    public YamlDocument? ReadDocument()
    {
        var text = ReadText();
        return text is null ? null : Parse(text);
    }

    /// <summary>Validate and publish the exact supplied YAML text, including its comments.</summary>
    public void WriteText(string yaml, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(yaml);
        WithWriter(_ => yaml, false, cancellationToken);
    }

    /// <summary>
    /// Read and update text under the cross-process writer mutex. Return null to leave the
    /// file alone. Exceptions discard the update. The callback must run synchronously.
    /// </summary>
    public void UpdateText(Func<string?, string?> update, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(update);
        WithWriter(bytes => update(Decode(bytes)), false, cancellationToken);
    }

    /// <summary>Update text if the writer mutex is available immediately.</summary>
    public bool TryUpdateText(Func<string?, string?> update, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(update);
        return WithWriter(bytes => update(Decode(bytes)), true, cancellationToken);
    }

    /// <summary>Acquire exclusive writer admission and capture the current bytes.</summary>
    public YamlTextTransaction LockText(CancellationToken cancellationToken = default) =>
        AcquireText(Timeout.Infinite, cancellationToken)!;

    /// <summary>Try to acquire exclusive writer admission without waiting.</summary>
    public YamlTextTransaction? TryLockText(CancellationToken cancellationToken = default) =>
        AcquireText(0, cancellationToken);

    /// <summary>Wait for writer admission until the timeout or cancellation.</summary>
    public YamlTextTransaction? LockText(TimeSpan timeout, CancellationToken cancellationToken = default)
    {
        if (timeout < TimeSpan.Zero || timeout.TotalMilliseconds > int.MaxValue)
            throw new ArgumentOutOfRangeException(nameof(timeout));
        return AcquireText((int)Math.Ceiling(timeout.TotalMilliseconds), cancellationToken);
    }

    private bool WithWriter(Func<byte[]?, string?> update, bool nonblocking, CancellationToken cancellationToken)
    {
        using var tx = nonblocking ? TryLockText(cancellationToken) : LockText(cancellationToken);
        if (tx is null) return false;
        if (update(tx.Baseline) is { } result) tx.Replace(result);
        return true;
    }

    private YamlTextTransaction? AcquireText(int timeout, CancellationToken cancellationToken)
    {
        if (inTransaction)
            throw new InvalidOperationException("Nested SharedYAML transactions are not supported.");
        cancellationToken.ThrowIfCancellationRequested();
        inTransaction = true;
        Mutex? mutex = null;
        bool acquired = false;
        try
        {
            mutex = new Mutex(false, mutexName);
            try
            {
                acquired = !cancellationToken.CanBeCanceled
                    ? mutex.WaitOne(timeout)
                    : WaitHandle.WaitAny([cancellationToken.WaitHandle, mutex], timeout) == 1;
            }
            catch (AbandonedMutexException)
            {
                acquired = true;
            }
            if (!acquired)
            {
                cancellationToken.ThrowIfCancellationRequested();
                return null;
            }

            using (var orphan = WindowsFiles.OpenStage(stagePath))
                if (orphan is not null)
                    WindowsFiles.Discard(orphan);
            var transaction = new YamlTextTransaction(this, mutex, ReadBytes());
            mutex = null;
            return transaction;
        }
        finally
        {
            if (mutex is not null && acquired)
                ReleaseWriter(mutex);
            else if (!acquired)
            {
                mutex?.Dispose();
                inTransaction = false;
            }
        }
    }

    internal static void ReleaseWriter(Mutex mutex)
    {
        try { mutex.ReleaseMutex(); }
        finally
        {
            mutex.Dispose();
            inTransaction = false;
        }
    }

    internal byte[] ReplaceText(byte[]? baseline, string yaml)
    {
        Parse(yaml);
        byte[] proposed = Utf8.GetBytes(yaml);
        if (!EqualBytes(baseline, proposed))
            Commit(baseline, proposed);
        return proposed;
    }

    private void Commit(byte[]? baseline, byte[] proposed)
    {
        WindowsFiles.Identity identity;
        using (var writer = WindowsFiles.CreateStage(stagePath))
        using (var output = new FileStream(writer, FileAccess.Write))
        {
            try
            {
                output.Write(proposed);
                output.Flush(flushToDisk: true);
                identity = WindowsFiles.ReadIdentity(writer);
            }
            catch
            {
                WindowsFiles.TryDiscard(writer);
                throw;
            }
        }

        using var staged = WindowsFiles.OpenStage(stagePath)
            ?? throw new IOException("Transaction stage disappeared.");
        if (WindowsFiles.ReadIdentity(staged) != identity)
            throw new IOException("Transaction stage was replaced.");
        try
        {
            if (!MatchesStage(staged, proposed))
                throw new IOException("Transaction stage contents changed.");

            using var current = WindowsFiles.OpenSnapshot(path);
            if (!EqualBytes(baseline, ReadHandle(current)))
                throw new YamlConflictException();
            if (current is not null)
            {
                using var latest = WindowsFiles.OpenSnapshot(path);
                if (latest is null || WindowsFiles.ReadIdentity(latest) != WindowsFiles.ReadIdentity(current))
                    throw new YamlConflictException();
            }
            try
            {
                WindowsFiles.Rename(staged, path, current is not null);
            }
            catch (IOException error) when (current is null
                && error.InnerException is Win32Exception { NativeErrorCode: 80 or 183 })
            {
                throw new YamlConflictException(error);
            }
        }
        catch
        {
            WindowsFiles.TryDiscard(staged);
            throw;
        }
    }

    private static bool EqualBytes(byte[]? left, byte[]? right) =>
        left is null ? right is null : right is not null && left.AsSpan().SequenceEqual(right);

    private byte[]? ReadBytes()
    {
        using var snapshot = WindowsFiles.OpenSnapshot(path);
        return ReadHandle(snapshot);
    }

    private static byte[]? ReadHandle(SafeFileHandle? handle)
    {
        if (handle is null)
            return null;
        using var buffer = new MemoryStream();
        var chunk = new byte[16 * 1024];
        long offset = 0;
        int count;
        while ((count = RandomAccess.Read(handle, chunk, offset)) != 0)
        {
            buffer.Write(chunk, 0, count);
            offset += count;
        }
        return buffer.ToArray();
    }

    private static bool MatchesStage(SafeFileHandle handle, byte[] expected)
    {
        if (RandomAccess.GetLength(handle) != expected.Length)
            return false;
        Span<byte> buffer = stackalloc byte[8192];
        int offset = 0;
        while (offset < expected.Length)
        {
            int count = RandomAccess.Read(handle, buffer[..Math.Min(buffer.Length, expected.Length - offset)], offset);
            if (count == 0 || !buffer[..count].SequenceEqual(expected.AsSpan(offset, count)))
                return false;
            offset += count;
        }
        return true;
    }

    internal static string? Decode(byte[]? bytes) => bytes is null ? null : Utf8.GetString(bytes);

    private static YamlDocument Parse(string yaml) => YamlValues.Parse(yaml);

    private static void VerifyName(string name)
    {
        if (string.IsNullOrEmpty(name) || name.Contains(':') || name.EndsWith('.') || name.EndsWith(' ')
            || (name.StartsWith(".shared-yaml-", StringComparison.OrdinalIgnoreCase)
                && name.EndsWith(".pending", StringComparison.OrdinalIgnoreCase)))
            throw new ArgumentException("Invalid or reserved YAML filename.", nameof(name));
    }
}

/// <summary>The document changed outside the active SharedYAML transaction.</summary>
public sealed class YamlConflictException : IOException
{
    internal YamlConflictException(Exception? inner = null) :
        base("The YAML file changed during the transaction.", inner) { }
}

using System.ComponentModel;
using System.Text;
using System.Threading.Channels;
using YamlDotNet.Core;
using YamlDotNet.RepresentationModel;

namespace SharedYaml;

/// <summary>The reason a subscription called its listener.</summary>
public enum YamlTextChangeKind
{
    /// <summary>The first valid observation, or recovery with unchanged data.</summary>
    Snapshot,
    /// <summary>The observed data changed, appeared, or disappeared.</summary>
    Changed,
    /// <summary>The file could not be read or parsed. The subscription continues.</summary>
    Invalidated,
    /// <summary>The directory notification could not continue.</summary>
    Stopped
}

/// <summary>A text observation or subscription error.</summary>
/// <param name="Kind">The reason for the notification.</param>
/// <param name="Text">The valid text, or null if absent.</param>
/// <param name="Error">The reason for an invalidation or failure.</param>
public sealed record YamlTextChange(YamlTextChangeKind Kind, string? Text, Exception? Error = null);

/// <summary>A value observation. A null node is missing, while YAML null is a present scalar.</summary>
/// <param name="Kind">The reason for the notification.</param>
/// <param name="Previous">The last valid value when this reports a change.</param>
/// <param name="Current">The current valid value.</param>
/// <param name="Error">The reason for an invalidation or failure.</param>
public sealed record YamlChange(YamlTextChangeKind Kind, YamlNode? Previous, YamlNode? Current,
    Exception? Error = null);

public sealed partial class YamlFile
{
    /// <summary>Observe exact valid text, including formatting and comments.</summary>
    /// <remarks>Dispose the subscription when finished. Callbacks run serially on a background task.</remarks>
    public IDisposable watch(Action<YamlTextChange> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);
        return new Subscription<string>(this, (text, _) => (text, text),
            (kind, _, value, error) => callback(new(kind, value, error)));
    }

    /// <summary>Observe the selected mapping value. An empty path observes the entire document.</summary>
    /// <remarks>Dispose the subscription when finished. Formatting-only edits do not report a value change.</remarks>
    public IDisposable watch(IReadOnlyList<string> path, Action<YamlChange> callback)
    {
        ArgumentNullException.ThrowIfNull(path);
        ArgumentNullException.ThrowIfNull(callback);
        string[] keys = path.ToArray();
        return new Subscription<YamlNode>(this, (_, root) =>
        {
            var node = YamlValues.Find(root, keys);
            return (node, YamlValues.Signature(node));
        }, (kind, previous, current, error) =>
            callback(new(kind, Copy(previous), Copy(current), error)));
    }

    private static YamlNode? Copy(YamlNode? node) =>
        node is null ? null : YamlValues.Copy(node);

    private sealed class Subscription<T> : IDisposable where T : class
    {
        private readonly object lifetime = new();
        private CancellationTokenSource? stop = new();
        private readonly FileSystemWatcher watcher;
        private readonly Channel<bool> hints = Channel.CreateBounded<bool>(1);
        private Exception? failure;

        internal Subscription(YamlFile document, Func<string?, YamlNode?, (T? Value, string? Key)> select,
            Action<YamlTextChangeKind, T?, T?, Exception?> callback)
        {
            watcher = new FileSystemWatcher(Path.GetDirectoryName(document.path)!)
            {
                NotifyFilter = NotifyFilters.FileName | NotifyFilters.Size
                    | NotifyFilters.LastWrite | NotifyFilters.Attributes
            };
            watcher.Created += OnChange;
            watcher.Changed += OnChange;
            watcher.Deleted += OnChange;
            watcher.Renamed += OnChange;
            watcher.Error += OnError;
            try
            {
                watcher.EnableRaisingEvents = true;
                var token = stop!.Token;
                _ = Task.Run(() => Run(document, select, callback, token));
            }
            catch
            {
                watcher.Dispose();
                stop!.Dispose();
                throw;
            }
        }

        private void OnChange(object sender, FileSystemEventArgs change) => hints.Writer.TryWrite(true);

        private void OnError(object sender, ErrorEventArgs args)
        {
            if (args.GetException() is not InternalBufferOverflowException)
                Interlocked.CompareExchange(ref failure, args.GetException(), null);
            hints.Writer.TryWrite(true);
        }

        private async Task Run(YamlFile file, Func<string?, YamlNode?, (T? Value, string? Key)> select,
            Action<YamlTextChangeKind, T?, T?, Exception?> callback, CancellationToken token)
        {
            bool hadValid = false;
            bool invalid = false;
            (T? Value, string? Key) previous = default;
            int retry = 0;
            try
            {
                while (!token.IsCancellationRequested)
                {
                    hints.Reader.TryRead(out _);
                    if (Volatile.Read(ref failure) is { } watcherFailure)
                    {
                        callback(YamlTextChangeKind.Stopped, null, null, watcherFailure);
                        break;
                    }
                    await Task.Delay(40, token).ConfigureAwait(false);
                    (T? Value, string? Key) current = default;
                    bool transient = false;
                    Exception? error = null;
                    try
                    {
                        byte[]? first = file.ReadBytes();
                        await Task.Delay(40, token).ConfigureAwait(false);
                        byte[]? second = file.ReadBytes();
                        if (!EqualBytes(first, second))
                            throw new SnapshotChangedException();
                        var text = Decode(second);
                        current = select(text, text is null ? null : Parse(text).RootNode);
                    }
                    catch (Exception cause) when (cause is IOException or UnauthorizedAccessException or YamlException or DecoderFallbackException)
                    {
                        error = cause;
                        transient = cause is SnapshotChangedException
                            || OperatingSystem.IsWindows() && cause.InnerException is Win32Exception { NativeErrorCode: 5 or 32 or 33 or 303 };
                    }
                    token.ThrowIfCancellationRequested();
                    if (error is not null)
                    {
                        if (!invalid && error is not SnapshotChangedException && (!transient || retry >= 2))
                        {
                            callback(YamlTextChangeKind.Invalidated, null, null, error);
                            invalid = true;
                        }
                    }
                    else
                    {
                        if (hadValid && previous.Key != current.Key)
                            callback(YamlTextChangeKind.Changed, previous.Value, current.Value, null);
                        else if (!hadValid || invalid)
                            callback(YamlTextChangeKind.Snapshot, null, current.Value, null);
                        previous = current;
                        hadValid = true;
                        invalid = false;
                    }

                    if (transient)
                    {
                        int delay = retry switch { 0 => 80, 1 => 240, 2 => 800, _ => 2000 };
                        retry = Math.Min(retry + 1, 3);
                        using var wait = CancellationTokenSource.CreateLinkedTokenSource(token);
                        wait.CancelAfter(delay);
                        try
                        {
                            await hints.Reader.WaitToReadAsync(wait.Token).ConfigureAwait(false);
                        }
                        catch (OperationCanceledException) when (!token.IsCancellationRequested) { }
                    }
                    else
                    {
                        retry = 0;
                        await hints.Reader.WaitToReadAsync(token).ConfigureAwait(false);
                    }
                }
            }
            catch (OperationCanceledException) when (token.IsCancellationRequested) { }
            finally
            {
                watcher.Dispose();
                lock (lifetime)
                {
                    stop!.Dispose();
                    stop = null;
                }
            }
        }

        public void Dispose()
        {
            lock (lifetime)
                stop?.Cancel();
        }
    }

    private sealed class SnapshotChangedException() : IOException("The snapshot changed while reading.");
}

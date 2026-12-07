using YamlDotNet.RepresentationModel;

namespace SharedYaml;

/// <summary>A working YAML document committed when the transaction callback returns successfully.</summary>
public sealed class YamlTransaction
{
    internal YamlNode? Root { get; private set; }
    internal YamlTransaction(YamlNode? root) => Root = root;

    /// <summary>Read a value. An empty path selects the whole document.</summary>
    public YamlLookup<T> Get<T>(IReadOnlyList<string> path) => YamlValues.ConvertTo<T>(YamlValues.Find(Root, path));

    /// <summary>Set a value, creating missing mapping ancestors.</summary>
    public void Set<T>(IReadOnlyList<string> path, T value)
    {
        ArgumentNullException.ThrowIfNull(path);
        var node = YamlValues.From(value);
        if (path.Count == 0)
        {
            Root = node;
            return;
        }
        Root ??= new YamlMappingNode();
        YamlNode current = Root;
        for (int i = 0; i < path.Count - 1; i++)
        {
            var parent = Mapping(current);
            var key = YamlValues.FindKey(parent, path[i]);
            if (key is null)
            {
                current = new YamlMappingNode();
                parent.Children.Add(YamlValues.StringKey(path[i]), current);
            }
            else current = parent.Children[key];
        }
        var target = Mapping(current);
        target.Children[YamlValues.FindKey(target, path[^1]) ?? YamlValues.StringKey(path[^1])] = node;
    }

    /// <summary>Remove a mapping entry. The root cannot be removed.</summary>
    public bool Remove(IReadOnlyList<string> path)
    {
        ArgumentNullException.ThrowIfNull(path);
        if (path.Count == 0) throw new ArgumentException("The document root cannot be removed.", nameof(path));
        YamlNode? current = Root;
        for (int i = 0; i < path.Count - 1 && current is not null; i++)
        {
            var parent = Mapping(current);
            var key = YamlValues.FindKey(parent, path[i]);
            current = key is null ? null : parent.Children[key];
        }
        if (current is null) return false;
        var target = Mapping(current);
        var entry = YamlValues.FindKey(target, path[^1]);
        return entry is not null && target.Children.Remove(entry);
    }

    private static YamlMappingNode Mapping(YamlNode node) => node as YamlMappingNode
        ?? throw new InvalidDataException("The YAML path passes through a non-mapping value.");
}

public sealed partial class YamlFile
{
    /// <summary>Read a typed value at a literal mapping path.</summary>
    public YamlLookup<T> Get<T>(IReadOnlyList<string> path) =>
        YamlValues.ConvertTo<T>(YamlValues.Find(ReadDocument()?.RootNode, path));

    /// <summary>Save a value at a literal mapping path.</summary>
    public void Set<T>(IReadOnlyList<string> path, T value) => Transaction(tx => { tx.Set(path, value); return true; });

    /// <summary>Remove a mapping entry and return whether it existed.</summary>
    public bool Remove(IReadOnlyList<string> path) => Transaction(tx => tx.Remove(path));

    /// <summary>Run a transaction. Exceptions discard changes made by the callback.</summary>
    /// <remarks>Complete the callback synchronously. The writer lock belongs to the calling thread.</remarks>
    public TResult Transaction<TResult>(Func<YamlTransaction, TResult> update, CancellationToken cancellationToken = default)
    {
        TryTransactionCore(update, out var result, false, cancellationToken);
        return result!;
    }

    /// <summary>Run a transaction if the writer lock is available immediately.</summary>
    public bool TryTransaction<TResult>(Func<YamlTransaction, TResult> update, out TResult? result,
        CancellationToken cancellationToken = default) =>
        TryTransactionCore(update, out result, true, cancellationToken);

    private bool TryTransactionCore<TResult>(Func<YamlTransaction, TResult> update, out TResult? result,
        bool nonblocking, CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(update);
        TResult? output = default;
        bool acquired = WithWriter(bytes =>
        {
            string? text = Decode(bytes);
            var root = text is null ? null : Parse(text).RootNode;
            string? before = YamlValues.Signature(root);
            var tx = new YamlTransaction(root is null ? null : YamlValues.Copy(root));
            output = update(tx);
            return tx.Root is { } changed && YamlValues.Signature(changed) != before
                ? YamlValues.Emit(changed) : null;
        }, nonblocking, cancellationToken);
        result = output;
        return acquired;
    }
}

using Microsoft.Win32.SafeHandles;

namespace SharedYaml;

/// <summary>A thread-bound writer with an exact byte snapshot for custom codecs and explicit recovery.</summary>
public sealed class YamlTextTransaction : IDisposable
{
    private readonly YamlFile file;
    private readonly int context = Environment.CurrentManagedThreadId;
    private SafeFileHandle? writer;
    private byte[]? baseline;

    internal YamlTextTransaction(YamlFile file, SafeFileHandle writer, byte[]? baseline)
    {
        this.file = file;
        this.writer = writer;
        this.baseline = baseline;
    }

    /// <summary>Read a copy of the original bytes. A missing file is null.</summary>
    public byte[]? bytes()
    {
        VerifyOwner();
        return baseline?.ToArray();
    }

    /// <summary>Read the UTF-8 snapshot without parsing YAML.</summary>
    public string? read()
    {
        VerifyOwner();
        return YamlFile.Decode(baseline);
    }

    /// <summary>Validate and publish the exact supplied text, even if the old snapshot is damaged.</summary>
    public void write(string yaml)
    {
        VerifyOwner();
        ArgumentNullException.ThrowIfNull(yaml);
        baseline = file.ReplaceText(baseline, yaml);
    }

    internal byte[]? Baseline => baseline;

    private void VerifyOwner()
    {
        ObjectDisposedException.ThrowIf(writer is null, this);
        if (Environment.CurrentManagedThreadId != context)
            throw new InvalidOperationException("Use and dispose the YAML writer on the owning thread.");
    }

    /// <summary>Release writer admission on the thread that acquired it.</summary>
    public void Dispose()
    {
        if (writer is null) return;
        VerifyOwner();
        YamlFile.ReleaseWriter(writer);
        writer = null;
    }
}

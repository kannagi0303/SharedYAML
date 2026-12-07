using System.Collections.Concurrent;
using System.Diagnostics;
using System.Globalization;
using SharedYaml;
using YamlDotNet.RepresentationModel;

if (args[0] == "hold-lock")
{
    using var abandoned = YamlFile.Open(Path.Combine(args[1], "settings.yaml")).LockText();
    File.WriteAllText(Path.Combine(args[1], ".shared-yaml-v3.pending"), "abandoned stage");
    File.WriteAllText(Path.Combine(args[1], "holder-ready"), "ready");
    Thread.Sleep(Timeout.Infinite);
    return;
}
if (args[0] == "increment")
{
    var doc = YamlFile.Open(Path.Combine(args[1], "settings.yaml"));
    for (int i = 0; i < 30; i++)
        doc.UpdateText(text => $"count: {int.Parse(text!.Split(':')[1], CultureInfo.InvariantCulture) + 1}\n");
    return;
}

static void Require(bool condition, string reason)
{
    if (!condition) throw new Exception(reason);
}

var root = args[1];
var path = Path.Combine(root, "settings.yaml");
var file = YamlFile.Open(path);
Require(file.ReadText() is null, "Expected a missing file.");
using var events = new BlockingCollection<YamlTextChange>();
using var watch = file.WatchText(events.Add);
static YamlTextChange Next(BlockingCollection<YamlTextChange> events, Func<YamlTextChange, bool> matches)
{
    var timeout = Stopwatch.StartNew();
    while (timeout.Elapsed < TimeSpan.FromSeconds(10))
    {
        if (!events.TryTake(out var change, TimeSpan.FromSeconds(1))) continue;
        if (change.Kind == YamlTextChangeKind.Stopped) throw new Exception("Watcher stopped.", change.Error);
        if (matches(change)) return change;
    }
    throw new Exception("Timed out waiting for subscription.");
}

Next(events, change => change.Kind == YamlTextChangeKind.Snapshot && change.Text is null);
const string exact = "# keep this comment\r\ncount: 0\r\n";
file.WriteText(exact);
Require(File.ReadAllText(path) == exact, "The first commit lost raw text.");
Next(events, change => change.Text == exact);
using (var opened = File.Open(path, FileMode.Open, FileAccess.Read, FileShare.Read | FileShare.Delete))
{
    file.WriteText("count: 0\n");
    using var old = new StreamReader(opened);
    Require(old.ReadToEnd() == exact, "A concurrent reader lost its prior snapshot.");
}

file.UpdateText(text =>
{
    Require(text == "count: 0\n", "Expected current baseline.");
    Require(Task.Run(() => !file.TryUpdateText(_ => throw new Exception("Should not enter"))).Result, "Busy mutex was not detected.");
    using var stop = new CancellationTokenSource(90);
    Require(Task.Run(() =>
    {
        try { file.WriteText("count: 9\n", stop.Token); return false; }
        catch (OperationCanceledException) { return true; }
    }).Result, "Waiting writer did not cancel.");
    return null;
});

try
{
    file.UpdateText(_ =>
    {
        string replacement = Path.Combine(root, "external.tmp");
        File.WriteAllText(replacement, "count: 1\n");
        File.Move(replacement, path, true);
        return "count: 2\n";
    });
    throw new Exception("Expected a conflict.");
}
catch (YamlConflictException) { }
Require(file.ReadText() == "count: 1\n", "Conflict overwrote external data.");

file.WriteText("count: 0\n");
File.WriteAllText(Path.Combine(root, ".shared-yaml-v3.pending"), "abandoned");
var writers = new List<Process>();
try
{
    for (int i = 0; i < 2; i++)
    {
        var rust = new ProcessStartInfo(args[2]) { UseShellExecute = false, CreateNoWindow = true };
        rust.ArgumentList.Add("increment");
        rust.ArgumentList.Add(root);
        writers.Add(Process.Start(rust)!);
        var dotnet = new ProcessStartInfo(Environment.ProcessPath!) { UseShellExecute = false, CreateNoWindow = true };
        dotnet.ArgumentList.Add("increment");
        dotnet.ArgumentList.Add(root);
        writers.Add(Process.Start(dotnet)!);
    }
    foreach (var writer in writers)
        Require(writer.WaitForExit(20000) && writer.ExitCode == 0, "A writer failed.");
}
finally
{
    foreach (var writer in writers)
    {
        if (!writer.HasExited) writer.Kill();
        writer.Dispose();
    }
}
var node = (YamlMappingNode)file.ReadDocument()!.RootNode;
Require(((YamlScalarNode)node.Children[new YamlScalarNode("count")]).Value == "120", "Cross-language writer lost an update.");
Next(events, change => change.Text == "count: 120\n");
File.WriteAllText(path, "count: [");
Next(events, change => change.Kind == YamlTextChangeKind.Invalidated);
Require(File.ReadAllText(path) == "count: [", "Watcher modified the invalid document.");
var editorStage = Path.Combine(root, "editor.tmp");
File.WriteAllText(editorStage, "# external\ncount: 121\n");
File.Move(editorStage, path, true);
Next(events, change => change.Text == "# external\ncount: 121\n");
file.WriteText("count: 122\n");
Next(events, change => change.Text == "count: 122\n");
File.Delete(path);
Next(events, change => change.Kind == YamlTextChangeKind.Changed && change.Text is null);
watch.Dispose();
Console.WriteLine("Package: exact text, concurrent reader, cancellation, conflict, 120 mixed writes, and editor watch/recovery passed.");
var typedPath = Path.Combine(root, "typed.yaml");
var typed = YamlFile.Open(typedPath);
Require(!typed.Get<int>(["counter"]).Found, "Expected a missing scalar.");
typed.WriteText("# old format\r\n1: numeric-key\r\n'1': string-key\r\ncounter: 0x2A\r\nempty: ~\r\nflag: TRUE\r\nsource: &source {n: 7}\r\nalias: *source\r\n");
Require(typed.Get<int>(["counter"]).Value == 42, "Integer did not resolve.");
Require(typed.Get<string>(["1"]).Value == "string-key", "Literal key collided with a numeric key.");
Require(typed.Get<string?>(["empty"]) is { Found: true, Value: null }, "YAML null was confused with missing.");
Require(typed.Get<bool>(["flag"]).Value, "Boolean did not resolve.");
string typedBefore = typed.ReadText()!;
typed.Set(["counter"], 42);
Require(typed.ReadText() == typedBefore, "Semantic no-op did not preserve original bytes.");
try
{
    typed.Transaction<int>(tx =>
    {
        tx.Set(["counter"], 999);
        throw new ApplicationException("rollback");
    });
    throw new Exception("Missing rollback.");
}
catch (ApplicationException e) when (e.Message == "rollback") { }
Require(typed.ReadText() == typedBefore, "Rollback changed the original bytes.");
var typedResult = typed.Transaction(tx =>
{
    tx.Set(["counter"], 41);
    tx.Set(["source", "n"], 8);
    tx.Set(["nested", "value"], "1");
    tx.Set<string?>(["present-null"], null);
    tx.Set(["decimals"], new double[] { 1.5, 2.5 });
    return tx.Get<int>(["counter"]).Value;
});
Require(typedResult == 41, "Transaction result was not carried through.");
Require(typed.Get<int>(["alias", "n"]).Value == 7, "Writing a mapping also mutated its alias.");
Require(typed.Get<string>(["nested", "value"]).Value == "1", "Numeric-looking string did not round trip.");
Require(typed.Get<double[]>(["decimals"]).Value!.SequenceEqual([1.5, 2.5]), "Sequence did not round trip.");
Require(typed.Get<string?>(["present-null"]) is { Found: true, Value: null }, "Set null did not persist.");
Require(!typed.Remove(["nested", "missing"]), "Unexpected removal.");
typed.Set(["remove-me"], true);
Require(typed.Remove(["remove-me"]) && !typed.Get<bool>(["remove-me"]).Found, "Remove did not delete the entry.");

typed.Set(["big"], ulong.MaxValue);
typed.Set(["small"], long.MinValue);
Require(typed.Get<ulong>(["big"]).Value == ulong.MaxValue, "UInt64 did not round trip.");
Require(typed.Get<long>(["small"]).Value == long.MinValue, "Int64 did not round trip.");
using (var typedCheck = Process.Start(new ProcessStartInfo(args[2])
{
    UseShellExecute = false,
    CreateNoWindow = true,
    ArgumentList = { "verify-mapping", root }
})!)
    Require(typedCheck.WaitForExit(10000) && typedCheck.ExitCode == 0, "Rust rejected C# structured mapping.");

try
{
    typed.WriteText("counter: 18446744073709551616\n");
    throw new Exception("Expected unsupported integer to fail.");
}
catch (YamlDotNet.Core.YamlException) { }
Require(typed.Get<int>(["counter"]).Value == 41, "Out-of-range write changed data.");
Console.WriteLine($"Runtime: {System.Runtime.InteropServices.RuntimeInformation.FrameworkDescription}");
using var typedEvents = new BlockingCollection<YamlChange>();
using var typedWatch = typed.Watch(["counter"], typedEvents.Add);
static YamlChange NextTyped(BlockingCollection<YamlChange> events, Func<YamlChange, bool> matches)
{
    var timeout = Stopwatch.StartNew();
    while (timeout.Elapsed < TimeSpan.FromSeconds(10))
    {
        if (!events.TryTake(out var change, TimeSpan.FromSeconds(1))) continue;
        if (change.Kind == YamlTextChangeKind.Stopped) throw new Exception("Value watcher stopped.", change.Error);
        if (matches(change)) return change;
    }
    throw new Exception("Timed out waiting for value subscription.");
}
static string? Scalar(YamlNode? node) => (node as YamlScalarNode)?.Value;
NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Snapshot && Scalar(change.Current) == "41");
typed.WriteText("# only presentation and an unrelated field\ncounter: 0x29\nextra: true\n");
Require(!typedEvents.TryTake(out _, 450), "Equivalent or unrelated YAML triggered a value notification.");
typed.WriteText("counter: '41'\n");
var changed = NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Changed && Scalar(change.Current) == "41");
Require(changed.Previous!.Tag != changed.Current!.Tag, "String and number were confused.");
typed.WriteText("counter: ~\n");
NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Changed && change.Current is not null);
typed.Remove(["counter"]);
NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Changed && change.Current is null);
File.WriteAllBytes(typedPath, [255, 254]);
NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Invalidated);
using (var writer = typed.LockText())
{
    Require(writer.ReadBytes()!.SequenceEqual(new byte[] {255, 254}), "Lost invalid baseline.");
    Require(Task.Run(() => typed.LockText(TimeSpan.FromMilliseconds(60)) is null).Result, "Timed writer acquired a busy lock.");
    writer.Replace("# restored\ncounter: 52\n");
}
NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Changed && Scalar(change.Current) == "52");

using var rustRead = Process.Start(new ProcessStartInfo(args[2])
{
    UseShellExecute = false,
    CreateNoWindow = true,
    ArgumentList = { "read-typed", root }
})!;
Require(rustRead.WaitForExit(10000) && rustRead.ExitCode == 0, "Rust rejected C# structured output.");
NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Changed && Scalar(change.Current) == "53");
using var holder = Process.Start(new ProcessStartInfo(Environment.ProcessPath!)
{
    UseShellExecute = false,
    CreateNoWindow = true,
    ArgumentList = { "hold-lock", root }
})!;
try
{
    Require(SpinWait.SpinUntil(() => File.Exists(Path.Combine(root, "holder-ready")), TimeSpan.FromSeconds(10)),
        "Could not start abandoned writer fixture.");
    Require(file.TryLockText() is null, "Cross-process writer was not held.");
    holder.Kill();
    Require(holder.WaitForExit(10000), "Abandoned writer did not exit.");
    using (var recovered = file.LockText(TimeSpan.FromSeconds(5)))
    {
        Require(recovered is not null, "Writer lock could not recover after process exit.");
        recovered!.Replace("count: 920\n");
    }
    Require(file.Get<int>(["count"]).Value == 920, "Could not publish after recovery.");
}
finally
{
    if (!holder.HasExited) holder.Kill();
}
Console.WriteLine("Typed operations and mixed mappings, 64-bit boundaries, rollback, aliases, writer guards, value subscriptions, and abandoned-writer recovery passed.");

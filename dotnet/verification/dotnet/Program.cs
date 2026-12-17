using System.Collections.Concurrent;
using System.Diagnostics;
using System.Globalization;
using SharedYaml;
using YamlDotNet.RepresentationModel;

if (args[0] == "hold-lock")
{
    using var abandoned = YamlFile.open(Path.Combine(args[1], "settings.yaml")).edit();
    File.WriteAllText(Path.Combine(args[1], ".shared-yaml-v4.pending"), "abandoned stage");
    File.WriteAllText(Path.Combine(args[1], "holder-ready"), "ready");
    Thread.Sleep(Timeout.Infinite);
    return;
}
if (args[0] == "increment")
{
    for (int i = 0; i < 30; i++)
    {
        // Reopen during competing replacements to exercise pathname stability.
        var doc = YamlFile.open(Path.Combine(args[1], "settings.yaml"));
        using var editor = doc.edit() ?? throw new Exception("Blocking admission returned null");
        string snapshot = editor.read() ?? throw new Exception($"Lost writer snapshot at iteration {i}.");
        int count = int.Parse(snapshot.Split(':')[1], CultureInfo.InvariantCulture);
        editor.write($"count: {count + 1}\n");
    }
    return;
}

static void Require(bool condition, string reason)
{
    if (!condition) throw new Exception(reason);
}

if (args[0] == "import")
{
    var sources = Directory.GetDirectories(args[1]);
    Require(sources.Length == 3, "Missing platform export.");
    foreach (string source in sources)
    {
        Console.WriteLine($"Opening {Path.GetFileName(source)}");
        var settings = Path.Combine(source, "settings.yaml");
        var imported = YamlFile.open(settings);
        const string original = "# portable\r\nname: 繁體中文 🎵\r\ncount: 7\r\n";
        Require(imported.read() == original && imported.get<string>(["name"]).Value == "繁體中文 🎵", "Changed export.");
        imported.write(original.Replace("7", "8"));
        Require(YamlFile.open(settings).get<int>(["count"]).Value == 8 && imported.read() == original.Replace("7", "8"),
            "Cannot continue editing on destination.");
        Require(Directory.GetFileSystemEntries(source).Length == 1, "Unexpected sidecar.");
    }
    return;
}

var root = args[1];
var path = Path.Combine(root, "settings.yaml");
var file = YamlFile.open(path);
var lockPath = Path.Combine(root, ".shared-yaml.lock");
Require(file.read() is null, "Expected a missing file.");
using (var guard = file.edit())
using (var busy = Process.Start(new ProcessStartInfo(args[2])
    { UseShellExecute = false, ArgumentList = { "busy", root } })!)
{
    Require(!File.Exists(lockPath), "C# created a lock file during admission.");
    Require(busy.WaitForExit(10000) && busy.ExitCode == 0, "Rust missed the C# lock.");
}
using (var rustHolder = Process.Start(new ProcessStartInfo(args[2])
    { UseShellExecute = false, ArgumentList = { "hold", root } })!)
{
    try
    {
        Require(SpinWait.SpinUntil(() => File.Exists(Path.Combine(root, "rust-ready")), 10000), "Rust lock timeout.");
        Require(!File.Exists(lockPath), "Rust created a lock file during admission.");
        Require(file.try_edit() is null, "C# missed the Rust lock.");
        Require(!file.try_tx<int>(_ => throw new Exception("Busy callback ran"), out _), "Busy transaction entered.");
    }
    finally
    {
        if (!rustHolder.HasExited) rustHolder.Kill();
        Require(rustHolder.WaitForExit(10000), "Rust holder did not exit.");
    }
}
if (args[0] == "portable")
{
    file.write("count: 0\n");
    file.write("count: 1\n");
    using var child = Process.Start(new ProcessStartInfo(args[2])
        { UseShellExecute = false, ArgumentList = { "increment", root } })!;
    Require(child.WaitForExit(30000) && child.ExitCode == 0, "Rust replacement failed.");
    Require(file.get<int>(["count"]).Value == 31, "Wrong count after replacement.");
    using var notifications = new BlockingCollection<YamlTextChange>();
    using var subscription = file.watch(notifications.Add);
    Next(notifications, e => e.Kind == YamlTextChangeKind.Snapshot && e.Text == "count: 31\n");
    using var observer = Process.Start(new ProcessStartInfo(args[2])
    {
        UseShellExecute = false, RedirectStandardOutput = true, RedirectStandardInput = true,
        ArgumentList = { "watch-portable", root }
    })!;
    try
    {
        void Expect(string state, YamlTextChangeKind kind, string? text)
        {
            Next(notifications, e => e.Kind == kind && e.Text == text);
            Acknowledge(state);
        }

        void Acknowledge(string state)
        {
            var line = observer.StandardOutput.ReadLineAsync().WaitAsync(TimeSpan.FromSeconds(15)).GetAwaiter().GetResult();
            Require(line == state, $"Expected Rust notification {state}, received {line ?? "EOF"}.");
        }

        Acknowledge("ready");
        file.write("count: 32\n");
        Expect("updated", YamlTextChangeKind.Changed, "count: 32\n");
        File.WriteAllText(path, "count: [");
        Expect("invalid", YamlTextChangeKind.Invalidated, null);
        var replacement = Path.Combine(root, "external.tmp");
        File.WriteAllText(replacement, "count: 33\n");
        File.Move(replacement, path, true);
        Expect("recovered", YamlTextChangeKind.Changed, "count: 33\n");
        File.Delete(path);
        Expect("deleted", YamlTextChangeKind.Changed, null);
        observer.StandardInput.WriteLine("recreate");
        Expect("recreated", YamlTextChangeKind.Changed, "count: 34\n");
        Require(observer.WaitForExit(10000) && observer.ExitCode == 0, "Rust observer failed.");
        Console.WriteLine("Both watchers observed update, invalid YAML, recovery, deletion and recreation.");
    }
    finally
    {
        if (!observer.HasExited) observer.Kill();
    }
    Require(!File.Exists(lockPath) && Directory.GetFileSystemEntries(root).Length == 2,
        "Expected only the YAML and the test readiness marker.");
    return;
}
using var events = new BlockingCollection<YamlTextChange>();
using var watch = file.watch(events.Add);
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
file.write(exact);
Require(File.ReadAllText(path) == exact, "The first commit lost raw text.");
Next(events, change => change.Text == exact);
using (var opened = File.Open(path, FileMode.Open, FileAccess.Read, FileShare.Read | FileShare.Delete))
{
    file.write("count: 0\n");
    using var old = new StreamReader(opened);
    Require(old.ReadToEnd() == exact, "A concurrent reader lost its prior snapshot.");
}

using (var editor = file.edit())
{
    var text = editor.read();
    Require(text == "count: 0\n", "Expected current baseline.");
    Require(Task.Run(() => file.try_edit() is null).Result, "Busy lock was not detected.");
    using var stop = new CancellationTokenSource(90);
    Require(Task.Run(() =>
    {
        try { file.write("count: 9\n", stop.Token); return false; }
        catch (OperationCanceledException) { return true; }
    }).Result, "Waiting writer did not cancel.");
}

try
{
    using (var editor = file.edit())
    {
        string replacement = Path.Combine(root, "external.tmp");
        File.WriteAllText(replacement, "count: 1\n");
        File.Move(replacement, path, true);
        editor.write("count: 2\n");
    }
    throw new Exception("Expected a conflict.");
}
catch (YamlConflictException) { }
Require(file.read() == "count: 1\n", "Conflict overwrote external data.");

file.write("count: 0\n");
File.WriteAllText(Path.Combine(root, ".shared-yaml-v4.pending"), "abandoned");
var writers = new List<Process>();
try
{
    for (int i = 0; i < 2; i++)
    {
        var rust = new ProcessStartInfo(args[2]) { UseShellExecute = false, CreateNoWindow = true };
        rust.ArgumentList.Add("increment");
        rust.ArgumentList.Add(root);
        rust.RedirectStandardError = true;
        writers.Add(Process.Start(rust)!);
        var dotnet = new ProcessStartInfo(Environment.ProcessPath!) { UseShellExecute = false, CreateNoWindow = true };
        dotnet.ArgumentList.Add("increment");
        dotnet.ArgumentList.Add(root);
        dotnet.RedirectStandardError = true;
        writers.Add(Process.Start(dotnet)!);
    }
    foreach (var writer in writers)
    {
        string name = Path.GetFileName(writer.StartInfo.FileName);
        Require(writer.WaitForExit(20000), $"{name} timed out after 20 seconds.");
        if (writer.ExitCode != 0)
            throw new Exception($"{name} exited with code {writer.ExitCode}. {writer.StandardError.ReadToEnd()}");
    }
}
finally
{
    foreach (var writer in writers)
    {
        if (!writer.HasExited) writer.Kill();
        writer.Dispose();
    }
}
var node = file.get<YamlMappingNode>([]).Value!;
Require(((YamlScalarNode)node.Children[new YamlScalarNode("count")]).Value == "120", "Cross-language writer lost an update.");
Next(events, change => change.Text == "count: 120\n");
File.WriteAllText(path, "count: [");
Next(events, change => change.Kind == YamlTextChangeKind.Invalidated);
Require(File.ReadAllText(path) == "count: [", "Watcher modified the invalid document.");
var editorStage = Path.Combine(root, "editor.tmp");
File.WriteAllText(editorStage, "# external\ncount: 121\n");
File.Move(editorStage, path, true);
Next(events, change => change.Text == "# external\ncount: 121\n");
file.write("count: 122\n");
Next(events, change => change.Text == "count: 122\n");
File.Delete(path);
Next(events, change => change.Kind == YamlTextChangeKind.Changed && change.Text is null);
watch.Dispose();
Console.WriteLine("Package: exact text, concurrent reader, cancellation, conflict, 120 mixed writes, and editor watch/recovery passed.");
var typedPath = Path.Combine(root, "typed.yaml");
var typed = YamlFile.open(typedPath);
Require(!typed.get<int>(["counter"]).Found, "Expected a missing scalar.");
typed.write("# old format\r\n1: numeric-key\r\n'1': string-key\r\ncounter: 0x2A\r\nempty: ~\r\nflag: TRUE\r\nsource: &source {n: 7}\r\nalias: *source\r\n");
Require(typed.get<int>(["counter"]).Value == 42, "Integer did not resolve.");
Require(typed.get<string>(["1"]).Value == "string-key", "Literal key collided with a numeric key.");
Require(typed.get<string?>(["empty"]) is { Found: true, Value: null }, "YAML null was confused with missing.");
Require(typed.get<bool>(["flag"]).Value, "Boolean did not resolve.");
string typedBefore = typed.read()!;
typed.set(["counter"], 42);
Require(typed.read() == typedBefore, "Semantic no-op did not preserve original bytes.");
try
{
    typed.tx<int>(tx =>
    {
        tx.set(["counter"], 999);
        throw new ApplicationException("rollback");
    });
    throw new Exception("Missing rollback.");
}
catch (ApplicationException e) when (e.Message == "rollback") { }
Require(typed.read() == typedBefore, "Rollback changed the original bytes.");
var typedResult = typed.tx(tx =>
{
    tx.set(["counter"], 41);
    tx.set(["source", "n"], 8);
    tx.set(["nested", "value"], "1");
    tx.set<string?>(["present-null"], null);
    tx.set(["decimals"], new double[] { 1.5, 2.5 });
    return tx.get<int>(["counter"]).Value;
});
Require(typedResult == 41, "Transaction result was not carried through.");
Require(typed.get<int>(["alias", "n"]).Value == 7, "Writing a mapping also mutated its alias.");
Require(typed.get<string>(["nested", "value"]).Value == "1", "Numeric-looking string did not round trip.");
Require(typed.get<double[]>(["decimals"]).Value!.SequenceEqual([1.5, 2.5]), "Sequence did not round trip.");
Require(typed.get<string?>(["present-null"]) is { Found: true, Value: null }, "Set null did not persist.");
Require(!typed.rm(["nested", "missing"]), "Unexpected removal.");
typed.set(["remove-me"], true);
Require(typed.rm(["remove-me"]) && !typed.get<bool>(["remove-me"]).Found, "Remove did not delete the entry.");

typed.set(["big"], ulong.MaxValue);
typed.set(["small"], long.MinValue);
Require(typed.get<ulong>(["big"]).Value == ulong.MaxValue, "UInt64 did not round trip.");
Require(typed.get<long>(["small"]).Value == long.MinValue, "Int64 did not round trip.");
using (var typedCheck = Process.Start(new ProcessStartInfo(args[2])
{
    UseShellExecute = false,
    CreateNoWindow = true,
    ArgumentList = { "verify-mapping", root }
})!)
    Require(typedCheck.WaitForExit(10000) && typedCheck.ExitCode == 0, "Rust rejected C# structured mapping.");

try
{
    typed.write("counter: 18446744073709551616\n");
    throw new Exception("Expected unsupported integer to fail.");
}
catch (YamlDotNet.Core.YamlException) { }
Require(typed.get<int>(["counter"]).Value == 41, "Out-of-range write changed data.");
Console.WriteLine($"Runtime: {System.Runtime.InteropServices.RuntimeInformation.FrameworkDescription}");
using var typedEvents = new BlockingCollection<YamlChange>();
using var typedWatch = typed.watch(["counter"], typedEvents.Add);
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
typed.write("# only presentation and an unrelated field\ncounter: 0x29\nextra: true\n");
Require(!typedEvents.TryTake(out _, 450), "Equivalent or unrelated YAML triggered a value notification.");
typed.write("counter: '41'\n");
var changed = NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Changed && Scalar(change.Current) == "41");
Require(changed.Previous!.Tag != changed.Current!.Tag, "String and number were confused.");
typed.write("counter: ~\n");
NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Changed && change.Current is not null);
typed.rm(["counter"]);
NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Changed && change.Current is null);
File.WriteAllBytes(typedPath, [255, 254]);
NextTyped(typedEvents, change => change.Kind == YamlTextChangeKind.Invalidated);
using (var writer = typed.edit())
{
    Require(writer.bytes()!.SequenceEqual(new byte[] {255, 254}), "Lost invalid baseline.");
    Require(Task.Run(() => typed.edit_for(TimeSpan.FromMilliseconds(60)) is null).Result, "Timed writer acquired a busy lock.");
    writer.write("# restored\ncounter: 52\n");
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
    Require(file.try_edit() is null, "Cross-process writer was not held.");
    holder.Kill();
    Require(holder.WaitForExit(10000), "Abandoned writer did not exit.");
    using (var recovered = file.edit_for(TimeSpan.FromSeconds(5)))
    {
        Require(recovered is not null, "Writer lock could not recover after process exit.");
        recovered!.write("count: 920\n");
    }
    Require(file.get<int>(["count"]).Value == 920, "Could not publish after recovery.");
}
finally
{
    if (!holder.HasExited) holder.Kill();
}
Require(!File.Exists(lockPath), "An operation left a lock file.");
Console.WriteLine("Typed operations and mixed mappings, 64-bit boundaries, rollback, aliases, writer guards, value subscriptions, and abandoned-writer recovery passed.");

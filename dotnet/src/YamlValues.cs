using System.Globalization;
using System.Numerics;
using System.Text;
using YamlDotNet.Core;
using YamlDotNet.Core.Events;
using YamlDotNet.RepresentationModel;
using YamlDotNet.Serialization;

namespace SharedYaml;

/// <summary>A lookup result. A present YAML null has Found set to true.</summary>
public readonly record struct YamlLookup<T>(bool Found, T? Value);

internal static class YamlValues
{
    private const string Core = "tag:yaml.org,2002:";
    private const string Str = Core + "str";
    private const string Null = Core + "null";
    private static readonly ISerializer Serializer = new SerializerBuilder()
        .WithQuotingNecessaryStrings(quoteYaml1_1Strings: true).Build();
    private static readonly IDeserializer Deserializer = new DeserializerBuilder()
        .WithTypeConverter(new IntegerReader()).Build();

    // The default YamlDotNet scalar conversion overflows for Int64.MinValue.
    // The document parser already emits these numbers in canonical decimal.
    private sealed class IntegerReader : IYamlTypeConverter
    {
        public bool Accepts(Type type) => !type.IsEnum && Type.GetTypeCode(type) is TypeCode.Byte or TypeCode.SByte
            or TypeCode.Int16 or TypeCode.UInt16 or TypeCode.Int32 or TypeCode.UInt32
            or TypeCode.Int64 or TypeCode.UInt64;

        public object ReadYaml(IParser parser, Type type, ObjectDeserializer rootDeserializer)
        {
            var scalar = parser.Consume<Scalar>();
            if (scalar.Style != ScalarStyle.Plain
                || !BigInteger.TryParse(scalar.Value, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out var value))
                throw new YamlException(scalar.Start, scalar.End, "Expected a YAML integer.");
            return Type.GetTypeCode(type) switch
            {
                TypeCode.Byte => (object)(byte)value,
                TypeCode.SByte => (sbyte)value,
                TypeCode.Int16 => (short)value,
                TypeCode.UInt16 => (ushort)value,
                TypeCode.Int32 => (int)value,
                TypeCode.UInt32 => (uint)value,
                TypeCode.Int64 => (long)value,
                TypeCode.UInt64 => (ulong)value,
                _ => throw new InvalidOperationException("Unsupported integer target.")
            };
        }

        public void WriteYaml(IEmitter emitter, object? value, Type type, ObjectSerializer serializer) =>
            throw new NotSupportedException("This converter is used only to read values.");
    }

    internal static YamlDocument Parse(string yaml)
    {
        using var input = new StringReader(yaml.StartsWith('\uFEFF') ? yaml[1..] : yaml);
        var stream = new YamlStream();
        stream.Load(new ResolvedScalars(new Parser(input)));
        return stream.Documents.Count switch
        {
            0 => new YamlDocument(new YamlScalarNode("null") { Tag = new TagName(Null) }),
            1 => stream.Documents[0],
            _ => throw new InvalidDataException("Expected a single YAML document.")
        };
    }

    internal static string Emit(YamlNode node)
    {
        using var output = new StringWriter(CultureInfo.InvariantCulture) { NewLine = "\n" };
        new YamlStream(new YamlDocument(node)).Save(output, assignAnchors: false);
        return output.ToString();
    }

    internal static YamlNode From<T>(T value) => value is YamlNode node
        ? Copy(Parse(Emit(node)).RootNode)
        : Copy(Parse(Serializer.Serialize(value)).RootNode);

    internal static YamlNode Copy(YamlNode node)
    {
        int budget = 100_000;
        return Copy(node, 0, ref budget);
    }

    private static YamlNode Copy(YamlNode node, int depth, ref int budget)
    {
        if (depth >= 128 || --budget < 0)
            throw new InvalidDataException("The YAML document exceeds the nesting or alias expansion limit.");
        switch (node)
        {
            case YamlScalarNode scalar:
                return new YamlScalarNode(scalar.Value) { Tag = scalar.Tag, Style = scalar.Style };
            case YamlSequenceNode sequence:
                var items = new YamlSequenceNode { Tag = sequence.Tag, Style = sequence.Style };
                foreach (var value in sequence.Children)
                    items.Add(Copy(value, depth + 1, ref budget));
                return items;
            case YamlMappingNode mapping:
                var entries = new YamlMappingNode { Tag = mapping.Tag, Style = mapping.Style };
                foreach (var pair in mapping.Children)
                    entries.Add(Copy(pair.Key, depth + 1, ref budget), Copy(pair.Value, depth + 1, ref budget));
                return entries;
            default:
                throw new InvalidDataException("Unsupported YAML node.");
        }
    }

    internal static YamlLookup<T> ConvertTo<T>(YamlNode? node)
    {
        if (node is null) return default;
        if (typeof(YamlNode).IsAssignableFrom(typeof(T)))
            return Copy(node) is T copy ? new(true, copy)
                : throw new InvalidDataException("YAML node type does not match the requested type.");
        if (node is YamlScalarNode scalar && (Kind(scalar) == Null))
        {
            if (default(T) is not null) throw new InvalidDataException("YAML null cannot be read as a non-nullable value.");
            return new(true, default);
        }
        if (typeof(T) == typeof(string))
        {
            if (node is not YamlScalarNode text || Kind(text) != Str)
                throw new InvalidDataException("Expected a YAML string.");
            return new(true, (T)(object)(text.Value ?? ""));
        }
        if (node is YamlScalarNode typed)
        {
            string kind = Kind(typed);
            Type target = Nullable.GetUnderlyingType(typeof(T)) ?? typeof(T);

            bool compatible = Type.GetTypeCode(target) switch
            {
                TypeCode.Boolean => kind == Core + "bool",
                TypeCode.Byte or TypeCode.SByte or TypeCode.Int16 or TypeCode.UInt16
                    or TypeCode.Int32 or TypeCode.UInt32 or TypeCode.Int64 or TypeCode.UInt64 => kind == Core + "int",
                TypeCode.Single or TypeCode.Double or TypeCode.Decimal => kind is Core + "int" or Core + "float",
                _ => true
            };
            if (!compatible && !target.IsEnum)
                throw new InvalidDataException("YAML scalar type does not match the requested type.");
        }
        using var input = new StringReader(Emit(node));
        return new(true, Deserializer.Deserialize<T>(new ClrScalarParser(new Parser(input))));
    }

    internal static YamlNode? Find(YamlNode? root, IReadOnlyList<string> path)
    {
        ArgumentNullException.ThrowIfNull(path);
        foreach (string component in path)
        {
            if (root is not YamlMappingNode map || FindKey(map, component) is not { } key)
                return null;
            root = map.Children[key];
        }
        return root;
    }

    internal static YamlNode? FindKey(YamlMappingNode map, string key) => map.Children.Keys
        .FirstOrDefault(node => node is YamlScalarNode scalar && Kind(scalar) == Str && scalar.Value == key);

    internal static YamlScalarNode StringKey(string key) =>
        new(key) { Style = ScalarStyle.DoubleQuoted };

    internal static string? Signature(YamlNode? node)
    {
        if (node is null) return null;
        var active = new HashSet<YamlNode>(ReferenceEqualityComparer.Instance);
        int remaining = 100_000;
        return Append(node, active, 0, ref remaining);
    }

    private static string Append(YamlNode node, HashSet<YamlNode> active, int depth, ref int remaining)
    {
        if (depth >= 128 || --remaining < 0 || !active.Add(node))
            throw new InvalidDataException("The YAML document exceeds the nesting or alias expansion limit.");
        try
        {
            string tag = node.Tag.IsEmpty ? "" : node.Tag.Value;
            if (node is YamlScalarNode scalar)
                return "s" + Part(Kind(scalar)) + Part(scalar.Value ?? "");
            var result = new StringBuilder();
            if (node is YamlSequenceNode seq)
            {
                result.Append('q').Append(Part(tag == Core + "seq" ? "" : tag));
                foreach (var item in seq.Children)
                    result.Append(Part(Append(item, active, depth + 1, ref remaining)));
            }
            else if (node is YamlMappingNode map)
            {
                result.Append('m').Append(Part(tag == Core + "map" ? "" : tag));
                var entries = new List<string>(map.Children.Count);
                foreach (var item in map.Children)
                    entries.Add(Part(Append(item.Key, active, depth + 1, ref remaining))
                        + Part(Append(item.Value, active, depth + 1, ref remaining)));
                entries.Sort(StringComparer.Ordinal);
                foreach (string entry in entries)
                    result.Append(Part(entry));
            }
            return result.ToString();
        }
        finally { active.Remove(node); }
    }

    private static string Part(string value) => value.Length.ToString(CultureInfo.InvariantCulture) + ":" + value;
    private static string Kind(YamlScalarNode scalar) => scalar.Tag.IsEmpty ? Str : scalar.Tag.Value;

    // Let CLR requests select their width and type. YamlDotNet otherwise
    // resolves an explicit !!int tag to Int32 before invoking the converter.
    private sealed class ClrScalarParser(IParser parser) : IParser
    {
        public ParsingEvent? Current { get; private set; }

        public bool MoveNext()
        {
            bool next = parser.MoveNext();
            Current = parser.Current;
            if (Current is Scalar scalar && !scalar.Tag.IsEmpty
                && scalar.Tag.Value is Core + "int" or Core + "bool" or Core + "float")
                Current = new Scalar(scalar.Anchor, TagName.Empty, scalar.Value, ScalarStyle.Plain,
                    true, true, scalar.Start, scalar.End);
            return next;
        }
    }

    private sealed class ResolvedScalars(IParser parser) : IParser
    {
        public ParsingEvent? Current { get; private set; }

        public bool MoveNext()
        {
            bool next = parser.MoveNext();
            Current = parser.Current;
            if (Current is Scalar scalar)
            {
                var resolved = Resolve(scalar);
                if (resolved is { } core)
                    Current = new Scalar(scalar.Anchor, new TagName(core.Tag), core.Text, ScalarStyle.Plain,
                        false, false, scalar.Start, scalar.End);
                else if (!scalar.Tag.IsEmpty && scalar.Tag.Value == Str)
                    Current = new Scalar(scalar.Anchor, TagName.Empty, scalar.Value, ScalarStyle.DoubleQuoted,
                        true, true, scalar.Start, scalar.End);
            }
            return next;
        }
    }

    private static (string Tag, string Text)? Resolve(Scalar scalar)
    {
        string value = scalar.Value;
        string tag = scalar.Tag.IsEmpty ? "" : scalar.Tag.Value;
        bool implicitPlain = tag.Length == 0 && scalar.Style == ScalarStyle.Plain;
        bool isNull = value is "~" or "null" or "Null" or "NULL" || (implicitPlain && value.Length == 0);
        if ((implicitPlain || tag == Null) && isNull)
            return (Null, "null");
        if (implicitPlain || tag == Core + "bool")
        {
            if (value is "true" or "True" or "TRUE") return (Core + "bool", "true");
            if (value is "false" or "False" or "FALSE") return (Core + "bool", "false");
        }
        string magnitude = value.Length > 0 && value[0] is '+' or '-' ? value[1..] : value;
        bool leadingZero = magnitude.Length > 1 && magnitude[0] == '0'
            && magnitude.All(char.IsAsciiDigit);
        if ((implicitPlain || tag == Core + "int") && !leadingZero && TryInteger(value, magnitude, out var integer))
        {
            // Rust yaml_serde resolves wider tokens but rejects them as document Values.
            if (integer < long.MinValue || integer > ulong.MaxValue)
                throw new YamlException(scalar.Start, scalar.End, "YAML integer is outside the SharedYAML value range.");
            return (Core + "int", integer.ToString(CultureInfo.InvariantCulture));
        }
        if ((implicitPlain || tag == Core + "float") && (!leadingZero || !implicitPlain))
        {
            var number = Float(value);
            if (number is not null) return (Core + "float", number);
        }
        if (tag is Null or Core + "bool" or Core + "int" or Core + "float")
            throw new YamlException(scalar.Start, scalar.End, "Invalid explicitly tagged YAML scalar.");
        return null;
    }

    private static string? Float(string value)
    {
        if (value is ".nan" or ".NaN" or ".NAN") return ".nan";
        if (value is ".inf" or ".Inf" or ".INF" or "+.inf" or "+.Inf" or "+.INF") return ".inf";
        if (value is "-.inf" or "-.Inf" or "-.INF") return "-.inf";
        if (!double.TryParse(value, NumberStyles.AllowLeadingSign | NumberStyles.AllowDecimalPoint
            | NumberStyles.AllowExponent, CultureInfo.InvariantCulture, out double number)
            || !double.IsFinite(number)) return null;
        if (number == 0) return "0.0";
        string text = number.ToString("R", CultureInfo.InvariantCulture);
        return text.Contains('.') || text.Contains('E') ? text : text + ".0";
    }

    private static bool TryInteger(string value, string magnitude, out BigInteger integer)
    {
        integer = 0;
        int radix = magnitude.StartsWith("0x", StringComparison.Ordinal) ? 16
            : magnitude.StartsWith("0o", StringComparison.Ordinal) ? 8
            : magnitude.StartsWith("0b", StringComparison.Ordinal) ? 2 : 10;
        ReadOnlySpan<char> digits = magnitude.AsSpan(radix == 10 ? 0 : 2);
        if (digits.IsEmpty || digits.Length > 128) return false;
        foreach (char digit in digits)
        {
            int n = char.IsAsciiDigit(digit) ? digit - '0'
                : char.ToLowerInvariant(digit) - 'a' + 10;
            if (n < 0 || n >= radix || (!char.IsAsciiDigit(digit) && !char.IsAsciiHexDigit(digit))) return false;
            integer = integer * radix + n;
        }
        if (value.StartsWith('-')) integer = -integer;
        return integer >= (BigInteger)Int128.MinValue && integer <= (BigInteger)UInt128.MaxValue;
    }
}

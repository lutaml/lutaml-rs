# frozen_string_literal: true

# Ruby oracle for tests/fixtures/type_helpers_corpus.json.
#
# Run with the recorded Ruby baseline and the pinned lutaml checkout:
#
#   ruby -I<lutaml-pinned>/lib tests/fixtures/type_helpers_oracle.rb \
#     > tests/fixtures/type_helpers_corpus.json
#
# Records the Ruby helper/predicate/accessor surfaces behind issue #219:
# Base64Binary/HexBinary encode and decode, Uri.valid_uri?, QName accessors,
# and the cast/valid?/model-validate outcomes for Token, IdRefs, NmTokens and
# Hostname.

require "json"
require "digest"
require "base64"
require "uri"
require "lutaml/model"

RUBY_REPOSITORY = ENV.fetch("LUTAML_RUBY", "/Users/mulgogi/src/lutaml/lutaml")
LUTAML_RUBY_REVISION = "e8da9859c01dfe0634dd925493380293795aa9e3"
RUBY_RELEASE = "v0.12.73"
INVENTORY_REVISION = "80d2be65160c79274f6f166a4c799389e4e3ba1c"

TYPE_FILES = %w[
  base64_binary hex_binary uri uri_reference qname uuid id_refs nm_tokens token
  email_address hostname ip_v4_address ip_v6_address metaschema_pattern
].freeze

T = Lutaml::Model::Type

def producer_hashes
  TYPE_FILES.to_h do |name|
    path = "lib/lutaml/model/type/#{name}.rb"
    content = File.binread(File.join(RUBY_REPOSITORY, path))
    [path, "sha256:#{Digest::SHA256.hexdigest(content)}"]
  end
end

def hex(bytes)
  bytes.each_byte.map { |byte| format("%02x", byte) }.join
end

BYTE_INPUTS = [
  "", "Hello", "Hello World", "Hello 世界", "A", "AB", "ABC", "ABCD",
  "Line 1\nLine 2", "Col1\tCol2", "  Space  \n  Newline  \t  Tab  ",
  (0..255).map(&:chr).join.b
].freeze

BASE64_DECODE_ERRORS = [
  "abc", "SGVsbG8", "A===", "!!!!", "AB==", "AC==", "AA=A", "SGVsbG8=\n",
  "SGVsbG8===", "SG Vs", "AA", "AA=", "AAAA=", "AAAA====", "====", "A",
  "-_8=", "____", "AA==AAAA", "SGVsbG8=AAAA", "Q===", "QB==", "QUJDRA",
  "QUJDRB==", "AA==  ", "é"
].freeze

HEX_DECODE_INPUTS = [
  "", "4", "abc", "zz", "Z", "0x41", "4g", "a b", "AB CD", "0aFF",
  "48656c6c6f", "48656C6C6F", "000102ff", "a", "g", "!", "/", ":", "_",
  "~", "é", "0a\nff", "00", "ff", "0", "12345"
].freeze

def binary_vectors
  base64_encode = BYTE_INPUTS.map do |input|
    { "input_hex" => hex(input), "encoded" => T::Base64Binary.encode(input) }
  end
  base64_decode = base64_encode.map do |vector|
    { "encoded" => vector["encoded"], "decoded_hex" => vector["input_hex"] }
  end
  BASE64_DECODE_ERRORS.each do |encoded|
    begin
      decoded = T::Base64Binary.decode(encoded)
      base64_decode << { "encoded" => encoded, "decoded_hex" => hex(decoded) }
    rescue ArgumentError => error
      base64_decode << { "encoded" => encoded, "error" => error.class.name }
    end
  end
  hex_encode = BYTE_INPUTS.map do |input|
    { "input_hex" => hex(input), "encoded" => T::HexBinary.encode(input) }
  end
  hex_decode = HEX_DECODE_INPUTS.map do |input|
    { "encoded" => input, "decoded_hex" => hex(T::HexBinary.decode(input)) }
  end
  {
    "base64" => { "encode" => base64_encode, "decode" => base64_decode },
    "hex" => { "encode" => hex_encode, "decode" => hex_decode }
  }
end

CURATED_URI_INPUTS = [
  "https://example.com/path",
  "http://example.com",
  "ftp://ftp.example.com/file.txt",
  "file:///path/to/file.xml",
  "mailto:user@example.com",
  "https://example.com/path?param=value&other=123",
  "https://example.com/path#section",
  "https://example.com/path%20with%20spaces",
  "/relative/path",
  "urn:isbn:0451450523",
  "http://[invalid",
  "http://example.com/path with spaces",
  "http://exa\tmple.com",
  "",
  "a b",
  " no ",
  "a\nb",
  "http://example.com/<x>",
  "http://example.com/x|y",
  "http://example.com/%zz",
  "http://example.com/%2",
  "http://example.com/%20",
  "http://example.com?q=a b",
  "http://example.com#a b",
  "http://example.com#a?b/c",
  "://x",
  "1http://x",
  "a:b",
  "a/b:c",
  "a:/b",
  "a://b",
  "a://",
  "a:///",
  "relative/path",
  "//host/path",
  "///path",
  "//",
  "http:",
  "http://[::1]:80/",
  "http://[::1",
  "http://[v1.x]:80/",
  "http://[v1.x]/",
  "http://[v.x]/",
  "http://[V1.x]/",
  "http://[]/",
  "http://[1.2.3.4]/",
  "http://[::ffff:1.2.3.4]/",
  "http://[1:2:3:4:5:6:7::]/",
  "http://[1:2:3:4:5:6:7:8]/",
  "http://[1:2:3:4:5:6:7::1.2.3.4]/",
  "http://[1:2:3:4:5::1.2.3.4]/",
  "http://example.com:abc",
  "http://example.com:65536/",
  "http://example.com:",
  "http:///path",
  "http://",
  "http://user:pass@example.com:8080/path?query=value#fragment",
  "http://@host/p",
  "http://user@/x",
  "//user@host:80/p",
  "//u@h@i/",
  "//:80/x",
  "http://ex%20ample.com",
  "http://ex%2Gample.com",
  "http://exämple.com",
  "mailto:",
  "mailto:x",
  "mailto:?subject=x",
  "mailto:user@example.com?subject=x",
  "mailto://x",
  "mailto://host?x",
  "MAILTO:user@example.com",
  "Mailto:",
  "mailto:a@b;c@d",
  "mailto:a@b,",
  "mailto:a@b@c",
  "mailto:%40",
  "http://x/?a b",
  "http://x/?a\"b",
  "http://x/?a\nb",
  "http://x/?a\\b",
  "http://x/#a b",
  "http://x/#a?b",
  "?q",
  "#f",
  "//x/",
  "///",
  "////",
  ":b",
  "1a:b",
  "foo:bar/baz",
  "foo:/bar",
  "foo://bar/baz",
  "ldap://host/dc=example",
  "ws://example.com/socket",
  "wss://example.com/socket",
  "ftp:x",
  "ftp:/x",
  "ftp://host/x",
  "ftp:?q",
  "FTP:x",
  "ftp://host/x#f",
  "ldap:x",
  "ldap:/x",
  "ldap://host/x#f",
  "ldap://host/x#",
  "ldaps:x",
  "ldaps://host/x#f",
  "ldaps:/x",
  "ldap:?q",
  "urn:x?%!!",
  "foo:bar?%!!",
  "http://h?%!!",
  "http://h/p?%!!",
  "a?%2g",
  "a?%gg",
  "a?%\tgg",
  "a?%%!",
  "a?x%!!",
  "mailto:a@b?%!!",
  "foo:?%!!",
  "foo:/p?%!!"
].freeze

def uri_fuzz_inputs
  rng = Random.new(20_270_101)
  alphabet = [
    "a", "Z", "0", "9", "-", ".", "_", "~", "!", "$", "&", "'", "(", ")",
    "*", "+", ",", ";", "=", ":", "@", "/", "?", "#", "[", "]", "%", "2",
    "0", "g", " ", "\t", "\n", "<", ">", "|", "\\", "^", "`", "{", "}", "\"",
    "é"
  ]
  vectors = []
  400.times do
    length = rng.rand(0..16)
    vectors << Array.new(length) { alphabet[rng.rand(alphabet.length)] }.join
  end
  pieces = [
    "http://", "https://", "ftp://", "file://", "mailto:", "urn:", "//", "/",
    "user:pass@", "example.com", "host", ":80", ":", "?q=", "#f", "%20",
    "%2", "%zz", "::1", "[", "]", "[::1]", "[v1.x]", "v", "a", "b", ".", "-"
  ]
  400.times do
    count = rng.rand(1..6)
    vectors << Array.new(count) { pieces[rng.rand(pieces.length)] }.join
  end
  vectors.uniq
end

def uri_outcome(input)
  T::Uri.valid_uri?(input) ? "valid" : "invalid"
rescue URI::InvalidComponentError
  "component_error"
rescue StandardError => error
  "error:#{error.class.name}"
end

def uri_vectors
  inputs = CURATED_URI_INPUTS + uri_fuzz_inputs
  inputs.uniq.map do |input|
    outcome = uri_outcome(input)
    entry = { "input" => input, "outcome" => outcome }
    entry["valid"] = true if outcome == "valid"
    entry["valid"] = false if outcome == "invalid"
    entry["component_error"] = true if outcome == "component_error"
    entry
  end
end

def qname_parse(input)
  qname = T::QName.new(input)
  {
    "input" => input,
    "prefix" => qname.prefix,
    "local_name" => qname.local_name,
    "namespace_uri" => qname.namespace_uri,
    "to_s" => qname.to_s
  }
end

def qname_vectors
  inputs = [
    "xs:string", "local", "p:local", "my-prefix:localName", "ns1:element123",
    "a:b:c", "1bad", "", ":", "a:", ":a", "::", "::a", "a::b", " : ",
    "a: b", "p:local:name"
  ]
  parts = [
    ["string", "xs", nil],
    ["element", nil, nil],
    ["element", "ex", "https://example.com"],
    ["", "p", nil],
    ["", nil, nil],
    [nil, nil, nil],
    [nil, "p", nil],
    ["x", "", "u"]
  ]
  from_parts = parts.map do |(local, prefix, namespace_uri)|
    qname = T::QName.from_parts(local_name: local, prefix: prefix,
                                namespace_uri: namespace_uri)
    {
      "local_name" => local,
      "prefix" => prefix,
      "namespace_uri" => namespace_uri,
      "parsed_prefix" => qname.prefix,
      "parsed_local_name" => qname.local_name,
      "parsed_namespace_uri" => qname.namespace_uri,
      "to_s" => qname.to_s
    }
  end
  original = T::QName.from_parts(local_name: "element", prefix: "ex",
                                 namespace_uri: "u")
  copy = T::QName.new(original)
  {
    "parse" => inputs.map { |input| qname_parse(input) },
    "from_parts" => from_parts,
    "cast" => [
      { "input" => "xs:string", "cast" => T::QName.cast("xs:string"),
        "serialize" => T::QName.serialize("xs:string") },
      { "input" => "p:local", "cast" => T::QName.cast("p:local"),
        "serialize" => T::QName.serialize("p:local") },
      { "input" => 123, "cast" => T::QName.cast(123),
        "serialize" => T::QName.serialize(123) }
    ],
    "copy" => {
      "prefix" => copy.prefix,
      "local_name" => copy.local_name,
      "namespace_uri" => copy.namespace_uri,
      "to_s" => copy.to_s
    }
  }
end

IDENTIFIER_TYPES = {
  "token" => :token,
  "idrefs" => :idrefs,
  "nmtokens" => :nmtokens,
  "hostname" => :hostname
}.freeze

IDENTIFIER_INPUTS = {
  "token" => [
    "token_1", "é1", "_x", "3rd", "e\u0301", "a b", "", "a-b.c", "１",
    "_private.v2-final", "a\u00a0b"
  ],
  "idrefs" => [
    "a1 b2", "a1  b2", "a1\tb2", "a1\nb2", " a1", "a1 ", "1a", "a1,b2", "",
    "a.b-c_d", "é", "a1\u00a0b2"
  ],
  "nmtokens" => [
    "en-US de-DE", "a.b:c-d", "a\tb", " a", "a ", "a,b", "", "é", "a\u00a0b",
    "123", "-x"
  ],
  "hostname" => [
    "example.com", "two words", "例.example", " x ", "x ", " x", "a\nb", "",
    "a\rb", "\u00a0", "a\u00a0b"
  ]
}.freeze

def identifier_token_vectors
  IDENTIFIER_TYPES.flat_map do |name, type_code|
    type_class = {
      "token" => T::Token, "idrefs" => T::IdRefs,
      "nmtokens" => T::NmTokens, "hostname" => T::Hostname
    }.fetch(name)
    model_class = Class.new(Lutaml::Model::Serializable) do
      attribute :value, type_code
      json { map "value", to: :value }
    end
    IDENTIFIER_INPUTS.fetch(name).map do |input|
      model = model_class.from_json({ "value" => input }.to_json)
      errors = model.validate
      {
        "type" => name,
        "input" => input,
        "cast" => type_class.cast(input),
        "valid" => type_class.valid?(input),
        "validate_errors" => errors.map { |error| error.class.name }
      }
    end
  end
end

puts JSON.pretty_generate({
  "schema_version" => 1,
  "generation" => "type-helpers-parity-v1",
  "source_revision" => LUTAML_RUBY_REVISION,
  "ruby_release" => RUBY_RELEASE,
  "ruby_engine" => "ruby #{RUBY_VERSION} (uri #{URI::VERSION})",
  "inventory_revision" => INVENTORY_REVISION,
  "producer" => producer_hashes,
  "binary" => binary_vectors,
  "uri" => uri_vectors,
  "qname" => qname_vectors,
  "identifier_tokens" => identifier_token_vectors
})

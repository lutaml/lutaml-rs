#!/usr/bin/env ruby
# frozen_string_literal: true

# Smoke test for an installed lutaml-rs gem — runs AFTER `gem install`,
# never against the source tree. The native extension is the product: the
# loaded Lutaml::Native surface must be the compiled extension.

require "json"

def pass(msg)
  puts "  PASS: #{msg}"
end

def fail!(msg)
  puts "  FAIL: #{msg}"
  exit 1
end

puts "Test 1: Loading lutaml_rs..."
begin
  require "lutaml_rs"
  pass "loaded lutaml_rs"
rescue LoadError => e
  fail!("could not load lutaml_rs: #{e.message}")
end

puts "Test 2: Native extension version and capabilities..."
begin
  version = Lutaml::Native::VERSION
  fail!("empty Lutaml::Native::VERSION") unless version.is_a?(String) && !version.empty?
  fail!("version mismatch: #{Lutaml::Native.version.inspect}") unless Lutaml::Native.version == version

  caps = Lutaml::Native.capabilities
  fail!("capabilities missing kv_hydrate: #{caps.inspect}") unless caps.include?(:kv_hydrate)
  fail!("capabilities missing kv_emit: #{caps.inspect}") unless caps.include?(:kv_emit)

  fail!("contract_version != 1") unless Lutaml::Native.contract_version == 1
  pass "Lutaml::Native #{version} (caps: #{caps.join(', ')})"
rescue StandardError => e
  fail!("#{e.class}: #{e.message}")
end

puts "Test 3: Registry wire protocol (pure Rust path)..."
begin
  response = JSON.parse(Lutaml::Native.registry_detect_json("{not json"))
  fail!("expected ok=false, got #{response.inspect}") unless response["ok"] == false
  unless response["error"].is_a?(Hash) &&
      response["error"]["kind"] == "invalid_request"
    fail!("expected a structured invalid_request error, got #{response["error"].inspect}")
  end
  pass "malformed registry request returns the structured invalid_request error"
rescue StandardError => e
  fail!("#{e.class}: #{e.message}")
end

puts "Test 4: Interop record refusal..."
begin
  LutamlRs::Record.parse('{"count":5}')
  fail!("expected ArgumentError for a non-portable JSON record")
rescue ArgumentError => e
  fail!("unexpected message: #{e.message}") unless e.message.include?("portable-exact-json-v1")
  pass "non-portable JSON rejected with ArgumentError"
rescue StandardError => e
  fail!("expected ArgumentError, got #{e.class}: #{e.message}")
end

puts "All smoke tests passed."

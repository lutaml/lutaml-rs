#!/usr/bin/env ruby
# frozen_string_literal: true

# Smoke test for an installed lutaml-rs gem — runs AFTER `gem install`,
# never against the repository source tree. The native extension is a hard
# requirement on platform gems: the plan executor, graph kernel and
# registry are the product.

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
  native = $LOADED_FEATURES.find { |path| path.include?("lutaml_rs_native") }
  fail!("native extension object was not loaded") unless native
  pass "loaded lutaml-rs #{Lutaml::Native.version} (#{native})"
rescue LoadError => e
  fail!("could not load lutaml_rs: #{e.message}")
end

puts "Test 2: Native module identity..."
begin
  fail!("Lutaml::Native is not defined") unless defined?(Lutaml::Native)
  fail!("VERSION mismatch") unless Lutaml::Native::VERSION == Lutaml::Native.version
  fail!("unexpected contract version") unless Lutaml::Native.contract_version == 1

  capabilities = Lutaml::Native.capabilities
  %i[kv_hydrate kv_emit graph registry].each do |capability|
    fail!("missing capability #{capability}") unless capabilities.include?(capability)
  end
  pass "native module reports contract #{Lutaml::Native.contract_version} with #{capabilities.length} capabilities"
rescue StandardError => e
  fail!("#{e.class}: #{e.message}")
end

puts "Test 3: Compiled bundle identity..."
begin
  identity = LutamlRs.validate_bundle
  unless identity.is_a?(LutamlRs::BundleIdentity)
    fail!("bundle identity is not a LutamlRs::BundleIdentity")
  end
  fail!("bundle id missing") unless identity.id
  fail!("bundle version missing") unless identity.version
  fail!("bundle checksum missing") unless identity.checksum
  fail!("bundle identity to_h mismatch") unless identity.to_h[:id] == identity.id
  pass "bundle #{identity.id} v#{identity.version} checksum #{identity.checksum[0, 12]}..."
rescue StandardError => e
  fail!("#{e.class}: #{e.message}")
end

puts "Test 4: Plan and native call..."
begin
  plan = {
    plan_version: 1,
    plans: {
      "smoke" => {
        plan_version: 1,
        format: "json",
        model: "Smoke",
        register: nil,
        rows: [
          {
            kind: "scalar",
            wire: "name",
            attribute: "name",
            type: "string",
            absent_action: "set",
          },
        ],
        unmapped: nil,
      },
    },
  }

  handle = Lutaml::Native.register_plan("Smoke", :json, nil, 1, plan)
  hydrated = Lutaml::Native.hydrate_kv(handle, '{"name":"ok"}')
  unless hydrated.is_a?(Lutaml::Native::ModelValue)
    fail!("hydrated value is not a Lutaml::Native::ModelValue")
  end
  fail!("unexpected hydrate result #{hydrated.inspect}") unless hydrated.name == "ok"
  pass "native plan hydration returned #{hydrated.inspect}"
rescue StandardError => e
  fail!("#{e.class}: #{e.message}")
end

puts ""
puts "All tests passed!"
exit 0

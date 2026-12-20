# frozen_string_literal: true

# Smoke test for an INSTALLED lutaml-rs gem (run after `gem install`,
# never from the source directory): the native extension must load and
# answer over the Rust engine.
require 'lutaml_rs'

abort 'FAIL: Lutaml::Native is not defined' unless defined?(Lutaml::Native)

version = Lutaml::Native.version
puts "native version: #{version}"
abort 'FAIL: native version is empty' if version.to_s.empty?

capabilities = Lutaml::Native.capabilities
puts "capabilities: #{capabilities.inspect}"
abort 'FAIL: kv_hydrate capability missing' unless capabilities.include?(:kv_hydrate)

abort 'FAIL: contract_version != 1' unless Lutaml::Native.contract_version == 1

identity = LutamlRs.validate_bundle
puts "bundle identity: #{identity.inspect}"
abort 'FAIL: bundle identity has no :id' unless identity.is_a?(Hash) && identity[:id]
abort 'FAIL: bundle identity has no :checksum' if identity[:checksum].to_s.empty?

puts 'SMOKE OK'

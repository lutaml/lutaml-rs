# frozen_string_literal: true

Gem::Specification.new do |spec|
  spec.name = 'lutaml-rs'
  spec.version = '0.1.0'
  spec.summary = 'Ruby bindings for the LutaML Rust runtime'
  spec.authors = ['Ribose']
  spec.homepage = 'https://github.com/lutaml/lutaml-rs'
  spec.license = 'BSD-2-Clause'
  spec.required_ruby_version = '>= 3.2'
  spec.files = Dir.glob('lib/**/*.rb') + Dir.glob('src/**/*.rs') +
               %w[Cargo.toml Cargo.lock build.rs extconf.rb README.md]
  spec.extensions = ['extconf.rb']
  spec.metadata['cargo_crate_name'] = 'lutaml-rs-native'
  spec.metadata['rubygems_mfa_required'] = 'true'

  spec.add_dependency 'rb_sys', '~> 0.9.130'
end

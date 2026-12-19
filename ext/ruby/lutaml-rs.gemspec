# frozen_string_literal: true

# `gem build path/to/lutaml-rs.gemspec` evaluates this file from the
# caller's working directory, while the gem's paths are relative to this
# directory. Anchor the build at the gem root (a standalone ext/ruby copy
# then builds without the repository root) and keep only real files.
if File.directory?(__dir__) && File.realpath(Dir.pwd) != File.realpath(__dir__)
  Dir.chdir(__dir__)
end

Gem::Specification.new do |spec|
  spec.name = 'lutaml-rs'
  spec.version = '0.1.0'
  spec.summary = 'Ruby bindings for the LutaML Rust runtime'
  spec.authors = ['Ribose']
  spec.homepage = 'https://github.com/lutaml/lutaml-rs'
  spec.license = 'BSD-2-Clause'
  spec.required_ruby_version = '>= 3.2'
  # Anchor the file list to the gemspec directory so `gem build` works from
  # any working directory (including a standalone copy of ext/ruby).
  spec.files = (Dir.glob('lib/**/*.rb') + Dir.glob('src/**/*.rs') +
                Dir.glob('spec/**/*.rb') + Dir.glob('fixtures/**/*') +
                %w[.rubocop.yml Cargo.lock Cargo.toml Gemfile README.md Rakefile
                   build.rs extconf.rb]).select { |path| File.file?(path) }
  # Build trees are never gem content; platform gems get their compiled
  # extension staged by rake-compiler/rb_sys, not from the working tree.
  spec.files.reject! { |f| f.include?('/target/') || f.start_with?('target/') }
  spec.files.reject! { |f| f =~ /\.(dll|so|dylib|lib|bundle)\z/ }
  spec.extensions = ['extconf.rb']
  spec.require_paths = ['lib']
  spec.metadata['cargo_crate_name'] = 'lutaml-rs-native'
  spec.metadata['homepage_uri'] = spec.homepage
  spec.metadata['source_code_uri'] = "#{spec.homepage}/tree/main/ext/ruby"
  spec.metadata['bug_tracker_uri'] = "#{spec.homepage}/issues"
  spec.metadata['rubygems_mfa_required'] = 'true'

  spec.add_dependency 'rb_sys', '~> 0.9.130'
end

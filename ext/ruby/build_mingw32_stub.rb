# frozen_string_literal: true

require 'rubygems/package'

# Builds the lib-only x64-mingw32 platform stub (the parsanol convention).
# The newest x64-mingw32 Ruby is 3.0, below this gem's >= 3.2 floor, so a
# native x64-mingw32 gem cannot exist. A pure-Ruby platform stub keeps the
# RubyGems platform matrix complete for resolvers.
Dir.chdir(__dir__)
spec = Gem::Specification.load('lutaml-rs.gemspec')
spec.platform = Gem::Platform.new('x64-mingw32')
spec.extensions = []
spec.files = spec.files.reject do |f|
  f.start_with?('src/') || f == 'build.rs' || f == 'extconf.rb' ||
    f == 'Cargo.lock' || f == 'Cargo.toml'
end
Gem::Package.build(spec)

# frozen_string_literal: true

require "rubygems/package"

# Builds the lib-only x64-mingw32 platform stub (the parsanol-ruby
# release protocol). The newest x64-mingw32 Ruby is 3.0, outside the
# cross-gem ABI set and this gem's Ruby >= 3.2 floor, so a native gem
# cannot exist for that platform; the stub keeps the RubyGems platform
# matrix complete for resolvers and installs nothing that builds.
spec = Gem::Specification.load("lutaml-rs.gemspec")
spec.platform = Gem::Platform.new("x64-mingw32")
spec.extensions = []
spec.files = spec.files.reject do |path|
  path == "extconf.rb" || path == "build.rs" ||
    path == "Cargo.toml" || path == "Cargo.lock" ||
    path.start_with?("src/")
end
Gem::Package.build(spec)

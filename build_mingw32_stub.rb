# frozen_string_literal: true

require "rubygems/package"

# Builds the lib-only x64-mingw32 platform stub (the parsanol-ruby release
# protocol). The newest x64-mingw32 Ruby is 3.0, outside the gem's Ruby
# floor (>= 3.2), so a native gem cannot exist for that platform; the stub
# carries the Ruby-side files so the platform matrix on RubyGems is
# complete for resolvers. Installing it compiles nothing; the native
# extension is optional (require "lutaml_rs" raises LoadError and the
# lutaml gem falls back to its Ruby lane).
Dir.chdir(File.expand_path("ext/ruby", __dir__)) do
  spec = Gem::Specification.load("lutaml-rs.gemspec")
  spec.platform = Gem::Platform.new("x64-mingw32")
  spec.extensions = []
  spec.files = spec.files.select do |f|
    f.start_with?("lib/") || f == "README.md"
  end
  Gem::Package.build(spec)
end

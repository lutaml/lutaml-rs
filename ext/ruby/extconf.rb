# frozen_string_literal: true

require 'mkmf'
require 'rb_sys/mkmf'

create_rust_makefile('lutaml_rs/lutaml_rs_native') do |config|
  config.extra_cargo_args = ['--locked']
end

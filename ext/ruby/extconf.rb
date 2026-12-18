# frozen_string_literal: true

require 'mkmf'
require 'rb_sys/mkmf'

create_rust_makefile('lutaml_rs/lutaml_rs_native') do |config|
  features = ENV.fetch('LUTAML_RS_NATIVE_FEATURES', '')
                .split(',').map(&:strip).reject(&:empty?)
  config.features = features unless features.empty?
  config.extra_cargo_args = ['--locked']
end

# frozen_string_literal: true

require 'bigdecimal'
require 'json'
require 'lutaml/model'
require 'lutaml/model/lml'
require 'lutaml_rs'

module Interop
  # Ruby declaration for the fixture’s nested model.
  class Tag < Lutaml::Model::Serializable
    attribute :name, :string
    attribute :weight, :float

    json do
      map 'name', to: :name
      map 'weight', to: :weight
    end
  end

  # Ruby declaration for the fixture’s root model.
  class Rec < Lutaml::Model::Serializable
    attribute :label, :string
    attribute :count, :integer
    attribute :counts, :integer, collection: true
    attribute :price, :decimal
    attribute :ratio, :float
    attribute :open, :boolean
    attribute :meta, :hash
    attribute :tag, Tag
    attribute :tags, Tag, collection: true

    json do
      map 'label', to: :label
      map 'count', to: :count
      map 'counts', to: :counts
      map 'price', to: :price
      map 'ratio', to: :ratio
      map 'open', to: :open
      map 'meta', to: :meta
      map 'tag', to: :tag
      map 'tags', to: :tags
    end
  end
end

RSpec.describe LutamlRs do
  let(:fixture) do
    path = File.expand_path('../../../tests/fixtures/ruby_portable_interop.json',
                            __dir__)
    JSON.parse(File.read(path))
  end

  it 'validates the portable fixture bundle' do
    expect(described_class.validate_bundle(JSON.generate(fixture.fetch('bundle')))).to be(true)
  end

  it 'rejects a bundle whose nested model is missing' do
    bundle = fixture.fetch('bundle')
    bundle.fetch('models').delete('Interop::Tag@default')

    expect { described_class.validate_bundle(JSON.generate(bundle)) }
      .to raise_error(ArgumentError, /Interop::Tag/)
  end

  it 'matches the Ruby serializer for the same record byte for byte' do
    instance = Interop::Rec.new(
      label: 'big', count: 9_007_199_254_740_993, counts: [-7, 0, 2**70],
      price: BigDecimal('1.5'), ratio: 1e20, open: false,
      meta: { 'key' => [1, nil] },
      tag: Interop::Tag.new(name: 't', weight: -0.0)
    )
    portable = Lutaml::Model::Lml.portable_json(instance)
    parsed = LutamlRs::Record.parse(portable)

    expect(parsed).to be_a(LutamlRs::Record)
    expect(parsed.serialize).to eq(portable)
  end

  it 'rejects a native JSON number at the portable integer boundary' do
    expect { LutamlRs::Record.parse('{"count":5}') }
      .to raise_error(ArgumentError, /portable-exact-json-v1/)
  end
end

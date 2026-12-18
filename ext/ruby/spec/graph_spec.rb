# frozen_string_literal: true

require 'json'
require 'lutaml_rs'

RSpec.describe 'Lutaml::Native graph host bindings' do
  let(:fixture) do
    path = File.expand_path('../../../tests/fixtures/graph/binding_sequence.json', __dir__)
    JSON.parse(File.read(path))
  end
  let(:schema) { fixture.fetch('schema') }

  def expect_graph_error(code)
    yield
    raise 'expected a Lutaml::Native::GraphError'
  rescue Lutaml::Native::GraphError => e
    expect(e.code).to eq(code)
    expect(e).to be_a(Lutaml::Native::Error)
    e
  end

  def replay_protocol(schema)
    graph = Lutaml::Native::Graph.new(schema)
    responses = fixture.fetch('requests').map do |request|
      graph.execute_json(JSON.generate(request))
    end
    [graph, responses]
  end

  def replay_direct(schema)
    graph = Lutaml::Native::Graph.new(JSON.generate(schema))
    root = graph.create('Person@default')
    expect(root.handle).to eq(1)
    expect(root.node_id).to eq(1)
    expect(root.model_id).to eq('Person@default')
    expect(root.name).to eq('local_name' => 'person', 'namespace_uri' => 'urn:test:person')

    root.set_attribute('name', 'Alice')
    root.set_attribute('age', 30)
    expect_graph_error(:cast_failed) { root.set_attribute('age', 'not-an-int') }
    expect_graph_error(:unknown_attribute) { root.set_attribute('missing', 'x') }

    address = graph.create('Address@default')
    expect(address.handle).to eq(2)
    root.set_attribute('address', address)
    graph.set_path('address.city', 'Paris')

    friend = graph.create('Person@default', parent: root, attribute: 'friends')
    expect(friend.handle).to eq(3)
    graph.set_path('friends[0].name', 'Bob')
    expect_graph_error(:index_out_of_bounds) { graph.set_path('tags[9]', 'A') }

    root.set_attribute('tags', %w[a b])
    root.insert('tags', 'x', 1)
    graph.move_path('tags', 0, 2)
    graph.remove_path('tags[1]')
    graph.set_path('tags[0]', 'A')

    other = graph.create('Person@default')
    expect(other.handle).to eq(4)
    graph.link(root, other, 'knows')
    graph.link(root, other, 'knows')
    expect_graph_error(:cyclic_reference) { graph.link(other, root) }
    expect_graph_error(:link_not_found) { graph.unlink(root, other, 'other') }
    expect(graph.get_path('tags[0]')).to eq('A')

    child = graph.create('Person@default', parent: root)
    expect(child.handle).to eq(5)
    extra = graph.create('Person@default')
    expect(extra.handle).to eq(6)
    graph.attach_child(root, extra)
    graph.move_child(root, 0, 1)
    graph.remove_child(root, 1)
    expect_graph_error(:index_out_of_bounds) { graph.move_path('tags', 0, 99) }

    graph.add_residue(root, 'kind' => 'comment', 'payload' => 'hello', 'position' => 0)
    root.set_attribute('meta', { 'k' => 'v', 'n' => 2 })
    root.set_attribute(
      { 'by' => 'name', 'namespace_uri' => 'urn:test:labels', 'local_name' => 'display-name' },
      'Dr'
    )
    graph.clear_path('meta')
    graph.remove_path('address.city')
    root.set_attribute('title', 'Ms')
    expect_graph_error(:required_attribute) { root.remove_attribute('title') }
    expect_graph_error(:required_attribute) { graph.remove_path('title') }
    expect_graph_error(:invalid_path) { graph.get_path('tags..name') }

    mentor = graph.create('Person@default', parent: root, attribute: 'mentor')
    expect(mentor.handle).to eq(7)
    expect(root.attribute('mentor')['value']).to eq(
      'kind' => 'single', 'value' => { 'kind' => 'node', 'node' => 7 }
    )
    expect(graph.get_path('address.city')['value']['kind']).to eq('absent')

    graph.remove_path('tags')
    expect(root.attribute('name')['value']).to eq(
      'kind' => 'single',
      'value' => { 'kind' => 'text', 'builtin' => 'string', 'value' => 'Alice' }
    )

    removable = graph.create('Person@default')
    expect(removable.handle).to eq(8)
    graph.remove_node(removable)
    root.set_attribute('name', 'Alicia')
    [graph, root, child]
  end

  it 'matches the shared Rust kernel responses and snapshot through execute_json' do
    graph, responses = replay_protocol(schema)
    expect(responses).to eq(fixture.fetch('responses'))
    expect(graph.snapshot_json).to eq(fixture.fetch('snapshot'))
    failed_codes = responses.map { |response| JSON.parse(response) }
                             .reject { |response| response['ok'] }
                             .map { |response| response['error']['code'] }
    expect(failed_codes).to eq(
      %w[
        cast_failed unknown_attribute index_out_of_bounds cyclic_reference
        link_not_found index_out_of_bounds required_attribute required_attribute
        invalid_path
      ]
    )
  end

  it 'matches the same snapshot through direct handle-view methods' do
    graph, root, child = replay_direct(schema)
    expect(graph.snapshot_json).to eq(fixture.fetch('direct_snapshot'))
    expect(graph.snapshot_json).to eq(fixture.fetch('snapshot'))

    lens = graph.compile_path('friends[0].name')
    expect(lens).to eq(
      'path' => 'friends[0].name',
      'kind' => 'attribute',
      'node' => 3,
      'model_id' => 'Person@default',
      'attribute_id' => 'name',
      'name' => { 'local_name' => 'name' }
    )
    expect(graph.children(root).map(&:handle)).to eq([6])
    expect(root.children.first.handle).to eq(6)
    expect(child.children).to eq([])
    expect(root.residue).to eq(
      [{ 'kind' => 'comment', 'payload' => 'hello', 'position' => 0 }]
    )
    expect(root.links).to eq(
      [{ 'from' => 1, 'to' => 4, 'label' => { 'local_name' => 'knows' } }]
    )
    expect(graph.nodes.first.handle).to eq(1)
    friend_slot = graph.get_path('friends[0].name')
    expect(friend_slot).to be_a(Hash)
    expect(friend_slot.dig('value', 'value', 'value')).to eq('Bob')
  end

  it 'materializes dirty sets, mutation log, and neutral value maps' do
    graph, root, = replay_direct(schema)
    dirty = graph.dirty
    expect(dirty['nodes']).to include(1)
    expect(dirty['attributes'].any? do |entry|
      entry['node'] == 1 &&
        entry['attributes'].any? { |key| key['attribute_id'] == 'name' }
    end).to be(true)
    expect(graph.mutation_log.length).to eq(JSON.parse(graph.snapshot_json)['revision'])
    graph.clear_dirty
    expect(graph.dirty).to eq('nodes' => [])

    expect(Lutaml::Native.to_neutral('a' => [1, true, nil])).to eq('a' => [1, true, nil])
    expect(Lutaml::Native.from_neutral('a' => [1, true, nil])).to eq('a' => [1, true, nil])
    expect(root.compile_path('')['kind']).to eq('node')
  end

  it 'round-trips snapshots and validates refusals' do
    graph = Lutaml::Native::Graph.from_snapshot(fixture.fetch('snapshot'))
    expect(graph.snapshot_json).to eq(fixture.fetch('snapshot'))
    expect(graph.revision).to eq(JSON.parse(fixture.fetch('snapshot'))['revision'])
    node = graph.node(1)
    expect(node.handle).to eq(1)
    expect(node.attribute('name').dig('value', 'value', 'value')).to eq('Alicia')
    expect(graph.schema_json).to eq(Lutaml::Native::Graph.new(schema).schema_json)

    error = expect_graph_error(:invalid_wire) do
      Lutaml::Native::Graph.from_snapshot('{}')
    end
    expect(error.message).to include('invalid_wire')
  end

  it 'reports deterministic error attributes and node handle identity' do
    graph = Lutaml::Native::Graph.new(schema)
    root = graph.create('Person@default')
    error = expect_graph_error(:cast_failed) { root.set_attribute('age', 'x') }
    expect(error.node).to eq(1)
    expect(error.attribute).to eq('age')
    expect(error.path).to be_nil
    path_error = expect_graph_error(:unknown_attribute) do
      root.set_attribute('missing', 'x')
    end
    expect(path_error.attribute).to eq('missing')

    same = graph.node(1)
    expect(same).to eq(root)
    expect(same.hash).to eq(root.hash)
    expect(same.shares_node?(root)).to be(true)
    expect(root).not_to eq(graph.create('Person@default'))
    expect(root.compile_path('')['kind']).to eq('node')
  end
end

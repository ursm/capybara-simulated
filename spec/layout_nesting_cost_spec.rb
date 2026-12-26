# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# A container asks a box how tall it is, then lays it out at the height it gives it — and is asked so itself: laid out
# again each time, a box in `n` such containers is laid out 2^n times. A pass keeps what each box came to under each set
# of conditions (`layout.rs`, "The answers of a pass"), so the layouts of a nest grow with its boxes and its depth. These
# count them, no time telling a slow machine from a slow layout.
RSpec.describe 'what a nest of containers costs to lay out', engine_global: true do
  around do |example|
    saved = ENV['CSIM_NL_REUSE_VERIFY']
    ENV['CSIM_NL_REUSE_VERIFY'] = nil
    example.run
  ensure
    ENV['CSIM_NL_REUSE_VERIFY'] = saved
  end

  LEAF = 'x<canvas width="4" height="2" style="height:100%"></canvas>'
  NESTS = {
    'a flexed column in a grid'                => '<div style="display:grid"><div style="display:flex;flex-direction:column"><div style="flex:1">',
    'a flexed column in a row'                 => '<div style="display:flex"><div style="display:flex;flex-direction:column;flex:1"><div style="flex:1">',
    'a flexed column of a min-height in a row' => '<div style="display:flex"><div style="display:flex;flex-direction:column;flex:1;min-height:90px"><div style="flex:1">a</div><div style="flex:1">',
    'a percentage height in a grid in a row'   => '<div style="display:flex"><div style="display:grid;flex:1"><div style="height:100%">',
    'a percentage height in a grid'            => '<div style="display:grid"><div style="height:100%">',
    'a percentage gap in a column in a row'    => '<div style="display:flex"><div style="display:flex;flex-direction:column;row-gap:5%">',
    'a ratio in a grid'                        => '<div style="display:grid;justify-items:start"><p style="height:100%;aspect-ratio:1;margin:0">a</p>',
    'a percentage height in a table cell'      => '<table style="height:100%"><tr><td style="height:40px"><div style="height:100%">',
    'a block after a float'                    => '<div><p>a</p><div style="float:left">f</div><div><p>b</p>',
    'a block that clears a float'              => '<div><div style="float:left">f</div><p>a</p><div style="clear:both">',
    'a first box that clears a float'          => '<div><div style="float:right;width:9px;height:900px"></div><div style="float:left">f</div><i style="display:block">a</i><div><div style="clear:left;margin-top:3px">',
    'a first box clear of its float'           => '<div><div style="float:left;height:3px">f</div><p>a</p><div><div style="clear:left;margin-top:3px">',
    'a first box its margin and its floats send to and fro' => '<div style="float:right;width:9px"></div><div><div style="clear:right"></div><div><div style="margin-top:-10px;float:left;width:120px;height:10px"></div><div style="float:right;width:90%;height:50px"></div><div style="margin-top:-10px;display:flow-root">',
    'a trimmed end every other box'            => ['<div style="margin-trim:block-end"><p>a</p><div>', '<b style="float:left">f</b><p></p></div><p></p></div>'],
    'a body beside stacked floats'             => '<div><div style="float:left"><b>User name</b></div><div style="float:left;clear:left"><small>three days ago</small></div><div style="overflow:hidden;padding:0 2%">a',
    'a body beside a tall and a wide float'    => '<div><div style="float:left;width:9px;height:99px"></div><div style="float:left;clear:left;width:20px;height:9px"></div><div style="overflow:hidden;padding:0 2%">a',
    'a row beside floats'                      => '<div><div style="float:left;width:9px;height:14px"></div><div style="float:left;clear:left;width:20px;height:900px"></div><div style="display:flex;padding:0 2%"><img style="width:4px;height:9px"><div>',
    'a column beside floats'                   => '<div><div style="float:left;width:9px;height:14px"></div><div style="float:left;clear:left;width:20px;height:900px"></div><div style="display:flex;flex-direction:column;padding:0 2%"><div>a',
    'a grid beside floats'                     => '<div><div style="float:left;width:9px;height:14px"></div><div style="float:left;clear:left;width:20px;height:900px"></div><div style="display:grid;padding:0 2%"><img style="width:4px;height:9px"><div>',
    'a table beside floats'                    => '<div><div style="float:left;width:9px;height:14px"></div><div style="float:left;clear:left;width:20px;height:900px"></div><table><tr><td style="padding:0 2%">a',
    'an inline block beside floats'            => '<div><div style="float:left;width:9px;height:14px"></div><div style="float:left;clear:left;width:20px;height:900px"></div><div style="overflow:hidden"><span style="display:inline-block;width:98%">',
    'a pulled inline block beside floats'      => '<div><div style="float:left;width:30px;height:20px"></div><div style="float:left;clear:left;width:45px;height:20px"></div><div style="float:left;clear:left;width:60px;height:60px"></div><div style="overflow:hidden"><p style="margin:0">a</p><div style="display:inline-block;width:98%;margin-top:-5px">',
    'a row of a ratio'                         => '<div style="display:flex;aspect-ratio:1">',
    'a column in a row of a height'            => '<div style="display:flex;height:100%"><div style="display:flex;flex-direction:column;flex:1">',
    'a scrolling row in a capped column'       => '<div style="display:flex;flex-direction:column;flex:0 0 auto;max-height:80%"><div style="height:50%">q</div><div style="display:flex;flex:1 1 auto;min-height:0;height:100%;overflow:auto"><div style="flex:1">b</div>',
    'a vertical block'                         => '<div style="writing-mode:vertical-rl"><div style="writing-mode:horizontal-tb">',
    'a vertical flex item'                     => '<div style="writing-mode:vertical-rl;display:flex"><div style="writing-mode:horizontal-tb">',
    'a vertical grid item'                     => '<div style="writing-mode:vertical-rl;display:grid"><div style="writing-mode:horizontal-tb;display:grid">',
    'a vertical block of a percentage height'  => '<div style="writing-mode:vertical-rl;height:90%"><div style="writing-mode:horizontal-tb;max-width:max-content">'
  }.freeze

  # How many times the boxes of `nest`, `depth` deep — with what comes after the box in each, where that tells — are laid
  # out: the page's first layout, then one at another width.
  def layouts(nest, depth)
    before, after = nest
    html = %(<!DOCTYPE html><meta charset="utf-8"><body style="margin:0;height:500px"><div id="r">#{before * depth}#{LEAF}#{after.to_s * depth})
    s    = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    s.visit '/'
    s.evaluate_script(<<~JS)
      (() => {
        const laidOut = () => (r.offsetHeight, __dom.layoutMeasureCounts()[5]);
        const first = laidOut();
        r.style.width = '502px';
        return [first, laidOut() - first];
      })()
    JS
  end

  # Twice as deep, a nest takes some four times the layouts at the most (a box under a float is asked about once more at each
  # level over it); one doubling with each level would take sixty-four times as many.
  NESTS.each do |name, nest|
    it "grows with the depth of #{name}, not with its power" do
      six, twelve = layouts(nest, 6), layouts(nest, 12)
      expect(six).to all(be > 6)   # …counted at all
      expect(twelve.zip(six)).to all(satisfy {|deep, shallow| deep <= shallow * 5 })
    end
  end
end

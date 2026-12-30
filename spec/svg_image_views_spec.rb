# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What of an SVG image the fragment of its URL shows (SVG 2 §16.3, "Linking into SVG content"): a `<view>`, an `svgView(…)`, a
# piece of it (`xywh=…`), and the element `:target` matches. Chrome's figures (159) and Firefox's (162), alike but where a
# comment tells them apart.
RSpec.describe 'the view of an SVG image its URL names' do
  # Four squares of 50: red, lime; blue, orange.
  VIEWED_IMAGE = <<~SVG
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
      <view id="corner" viewBox="50 50 50 50"/>
      <view id="wide" viewBox="0 0 100 50"/>
      <view id="broken" viewBox="junk"/>
      <view id="far end" viewBox="50 0 50 50"/>
      <style>#mark { display: none } #mark:target { display: inline }</style>
      <rect width="50" height="50" fill="red"/>
      <rect x="50" width="50" height="50" fill="lime"/>
      <rect y="50" width="50" height="50" fill="blue"/>
      <rect x="50" y="50" width="50" height="50" fill="orange"/>
      <rect id="mark" width="100" height="100" fill="black"/>
    </svg>
  SVG
  VIEW_COLOURS = {
    [255, 0, 0]     => 'red',
    [0, 255, 0]     => 'lime',
    [0, 0, 255]     => 'blue',
    [255, 165, 0]   => 'orange',
    [0, 0, 0]       => 'black',
    [255, 255, 255] => 'white'
  }.freeze

  let(:requests) { [] }

  def page(body)
    simulated_session(lambda {|env|
      if env['PATH_INFO'] == '/i.svg'
        requests << '/i.svg'
        next [200, {'content-type' => 'image/svg+xml', 'cache-control' => 'no-store'}, [VIEWED_IMAGE]]
      end
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><style>body { margin: 0 } img, div { display: block; width: 100px; height: 100px }</style>#{body}"]]
    }).tap { _1.visit '/' }
  end

  # The colours at the middles of the quarters of the 100px box at the page's corner.
  def quarters(session)
    Dir.mktmpdir do |dir|
      png = Raster.read(session.save_screenshot(File.join(dir, 'page.png')))
      [[25, 25], [75, 25], [25, 75], [75, 75]].map {|x, y| VIEW_COLOURS.fetch(png[x, y][0, 3]) }
    end
  end

  whole = %w[red lime blue orange]
  {
    'nothing'                                                      => ['',                                                       whole],
    'a <view>'                                                     => ['#corner',                                                %w[orange] * 4],
    'a <view> of a percent-encoded name'                           => ['#far%20end',                                             %w[lime] * 4],
    'no element'                                                   => ['#none',                                                  whole],
    'an element :target matches'                                   => ['#mark',                                                  %w[black] * 4],
    'an svgView()'                                                 => ['#svgView(viewBox(0,50,50,50))',                          %w[blue] * 4],
    'an svgView() with no preserved aspect ratio'                  => ['#svgView(viewBox(0,0,100,50);preserveAspectRatio(none))', %w[red lime red lime]],
    'an svgView() with a comma between its attributes'             => ['#svgView(viewBox(0,50,50,50),preserveAspectRatio(none))', whole],
    'an svgView() of a viewBox with no area'                       => ['#svgView(viewBox(0,0,0,50))',                            %w[white] * 4],
    # "Each type may only occur at most one time in a correctly formed" one: Firefox (Chrome has the last)
    'an svgView() of two viewBoxes'                                => ['#svgView(viewBox(0,0,50,50);viewBox(0,50,50,50))',        whole],
    # "applied after" the viewBox's, from the corner: Chrome (Firefox has it about the middle of the box)
    'an svgView() with a transform'                                => ['#svgView(transform(translate(50,0)))',                   %w[white red white blue]],
    # Firefox (Chrome shows the whole)
    'a piece of it'                                                => ['#xywh=50,0,50,50',                                       %w[lime] * 4],
    'a piece of no area'                                           => ['#xywh=50,0,0,50',                                        whole],
    'a piece whose numbers have a sign'                            => ['#xywh=-50,0,100,100',                                    whole],
    # As much of it as there is, 150px each way: Firefox (whose own size for this image is 300)
    'a piece past its edge'                                        => ['#xywh=0,0,1000,1000',                                    %w[red white white white]],
    # An error, "which must be ignored"
    'a <view> whose viewBox is none'                               => ['#broken',                                                whole],
    'an svgView() whose viewBox has a negative side'               => ['#svgView(viewBox(50,0,-50,50))',                         whole],
    'an svgView() with the zoomAndPan SVG 1.1 had'                 => ['#svgView(zoomAndPan(magnify);viewBox(50,50,50,50))',     %w[orange] * 4],
    'an svgView() that ends in a semicolon'                        => ['#svgView(viewBox(50,50,50,50);)',                       %w[orange] * 4],
    'an svgView() of an invalid preserveAspectRatio'               => ['#svgView(viewBox(50,50,50,50);preserveAspectRatio(x))', whole],
    'an svgView() of an invalid zoomAndPan'                        => ['#svgView(zoomAndPan(x);viewBox(50,50,50,50))',          whole],
    'a view and something that is no time'                         => ['#corner&x=1',                                            whole],
    'a time and a view'                                            => ['#t=2&corner',                                            whole],
    'a time and a piece'                                           => ['#t=2&xywh=50,0,50,50',                                   %w[lime] * 4],
    # "Possibly combined using the & sign": Firefox (Chrome shows the whole)
    'a view and a time'                                            => ['#corner&t=2',                                            %w[orange] * 4]
  }.each do |name, (fragment, shown)|
    it "shows #{name}" do
      expect(quarters(page("<img src='/i.svg#{fragment}'>"))).to eq(shown)
    end
  end

  it 'is what a background, a mask and an SVG <image> show too' do
    expect(quarters(page("<div style='background: url(/i.svg#corner)'></div>"))).to eq(%w[orange] * 4)
    expect(quarters(page("<div style='background: blue; mask: url(\"/i.svg#svgView(viewBox(-50,0,100,100))\")'></div>"))).to eq(%w[white blue white blue])
    expect(quarters(page("<svg width=100 height=100 style='display:block'><image href='/i.svg#corner' width=100 height=100 /></svg>"))).to eq(%w[orange] * 4)
  end

  it 'has the natural size of its viewBox' do
    session = page("<img src='/i.svg#wide' style='width: 80px; height: auto'><img src='/i.svg' style='width: 80px; height: auto'>")
    expect(session.evaluate_script('[...document.images].map((i) => i.offsetHeight)')).to eq([40, 80])
  end

  # HTML's list of available images goes by the whole URL, and Fetch's HTTP cache by it without the fragment: Firefox, where
  # Chrome shares one image, `no-store` or not.
  it 'is asked for again by another fragment where the response is not to be kept' do
    page("<img src='/i.svg#corner'><img src='/i.svg'><img src='/i.svg#corner'><div style='background: url(/i.svg#wide)'></div>")
    expect(requests).to eq(%w[/i.svg] * 3)
  end
end

# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What a user's pointer over an image with a map is on (HTML §4.8.14, image_map.rs): the `<area>` of the map there, where
# `elementFromPoint` answers the image. Measured in Chrome 159 and Firefox 162.
RSpec.describe 'the areas of an image map' do
  image = lambda {|attributes = 'usemap="#m"', style = ''|
    %(<img id="i" #{attributes} width="100" height="100" style="display: block; #{style}" src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7">)
  }
  page = lambda {|body|
    "<!doctype html><style>body { margin: 0 }</style>#{body}" \
      "<script>heard = []; document.addEventListener('click', (e) => heard.push(e.target.id));</script>"
  }
  open = lambda {|example, body|
    example.simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [page.(body)]] }).tap {|s| s.visit '/' }
  }
  # What a click of the user's at each point of the body is on.
  clicked = lambda {|session, points|
    points.map {|x, y|
      session.find('html').click(x:, y:, offset: true)
      session.evaluate_script('heard.pop()')
    }
  }

  {
    'the first in tree order, one of the default shape too (the spec\'s and Firefox\'s: Chrome has that one last)' =>
      [image.() + '<map name="m"><area id="a" shape="rect" coords="0,0,30,30"><area id="b" shape="rect" coords="0,0,60,60"><area id="d" shape="default"><area id="n" coords="80,80,90,90"></map>',
       {[10, 10] => 'a', [30, 30] => 'a', [40, 40] => 'b', [85, 85] => 'd'}],
    'the shape each keyword names, a rectangle for one that is none' =>
      [image.() + '<map name="m"><area id="a" shape="circ" coords="20,20,10"><area id="b" shape="RECTANGLE" coords="60,20,40,0"><area id="c" shape="polygon" coords="70,0,100,0,100,30,5">' \
                  '<area id="d" shape="foo" coords=" 0;40 ; 20 60px"><area id="e" coords="40,40,60,60,9"></map>',
       {[20, 29] => 'a', [28, 28] => 'i', [50, 10] => 'b', [90, 5] => 'c', [75, 20] => 'i', [10, 50] => 'd', [50, 50] => 'e'}],
    'none of too few numbers, nor a circle of no radius (the spec\'s and Chrome\'s: Firefox hits its centre)' =>
      [image.() + '<map name="m"><area id="a" shape="rect" coords="40,0,60"><area id="b" shape="circle" coords="80,20,0"><area id="c" shape="poly" coords="0,0,50,0,50"></map>',
       {[50, 1] => 'i', [80, 20] => 'i', [40, 0] => 'i'}],
    'from the corner of the image, not of its box (the spec\'s and Firefox\'s)' =>
      [image.('usemap="#m"', 'padding: 10px; border: 5px solid') + '<map name="m"><area id="a" coords="0,0,30,30"></map>',
       {[10, 10] => 'i', [16, 16] => 'a', [44, 44] => 'a', [47, 47] => 'i'}],
    'as the image is transformed' =>
      [image.('usemap="#m"', 'transform: scale(2); transform-origin: 0 0') + '<map name="m"><area id="a" coords="0,0,30,30"></map>', {[50, 50] => 'a', [70, 70] => 'i'}],
    'of the first map of the name or the id after the first #' =>
      [image.('usemap="x.html#m"') + '<map id="m" style="display: none"><div><area id="a" coords="0,0,30,30"></div></map><map name="m"><area id="b" shape="default"></map>',
       {[10, 10] => 'a', [50, 50] => 'i'}],
    'none of a name in another case, nor of one with no #' =>
      [image.('usemap="#M"') + image.('usemap="m"') + '<map name="m"><area id="a" shape="default"></map>', {[10, 10] => 'i', [10, 110] => 'i'}]
  }.each do |what, (body, points)|
    it "are #{what}" do
      session = open.(self, body)
      expect(points.keys.zip(clicked.(session, points.keys)).to_h).to eq(points)
    end
  end

  it 'are followed as links, in place of the link round the image, and hovered' do
    session = open.(self, "<a id='l' href='#l'>#{image.()}</a>" \
                                      '<map name="m"><area id="a" coords="0,0,60,60" href="#a"><area id="n" coords="60,0,90,30"></map>')
    session.find('#i').click
    expect(session.evaluate_script('[location.hash, heard.pop(), [...document.querySelectorAll(":hover")].pop().id]')).to eq(%w[#a a a])
    session.find('#i').click(x: 70, y: 10, offset: true)
    expect(session.evaluate_script('[location.hash, heard.pop()]')).to eq(%w[#a n])
    session.find('#i').click(x: 70, y: 80, offset: true)
    expect(session.evaluate_script('[location.hash, heard.pop(), document.elementFromPoint(10, 10).id]')).to eq(%w[#l i i])
  end
end

# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The document an image, an audio or a video response is shown in (HTML "read media", media_document.rs): what a link to a
# file opens. Its markup is Chrome 159's, Firefox 162's another; both have one element for the media, the image taken of the
# response itself, and a Content Security Policy no say in it.
RSpec.describe 'a media document' do
  png = File.binread(File.expand_path('wpt/content-security-policy/support/pass.png', __dir__))

  let(:requests) { [] }
  let(:headers)  { {} }
  let(:session) {
    simulated_session(->(env) {
      requests << env['PATH_INFO']
      case env['PATH_INFO']
      when '/'       then [200, {'content-type' => 'text/html'}, ['<a href="/files/caf%C3%A9.png?v=1">image</a><iframe src="/files/b.png" width=300 height=200></iframe>']]
      when /\.png\z/ then [200, {'content-type' => 'image/png'}.merge(headers), [png]]
      when '/broken' then [200, {'content-type' => 'image/png'}, ['no image']]
      else [200, {'content-type' => 'audio/mpeg'}, ['']]
      end
    })
  }

  it 'shows an image with no request of its own, in the middle of the window' do
    session.visit '/'
    session.click_link 'image'
    expect(requests).to eq(%w[/ /files/b.png /files/caf%C3%A9.png])
    expect(session.title).to eq('café.png (168×64)')
    image = session.find('img')
    expect(image[:src]).to eq('http://www.example.com/files/caf%C3%A9.png?v=1')
    expect(session.evaluate_script(<<~JS)).to eq([true, 168, 428, 352, 'image/png', '[object HTMLDocument]'])
      (() => {
        const img = document.images[0], box = img.getBoundingClientRect();
        return [img.complete, img.naturalWidth, box.x, box.y, document.contentType, String(document)];
      })()
    JS
    session.go_back
    expect(session).to have_link('image')
  end

  it 'has the image at the start of a frame' do
    session.visit '/'
    session.within_frame do
      expect(session.evaluate_script('(() => { const b = document.images[0].getBoundingClientRect(); return [b.x, b.y, b.width]; })()')).to eq([0, 0, 168])
    end
  end

  context 'with a policy' do
    let(:headers) { {'content-security-policy' => "default-src 'none'"} }

    it 'shows the image, and holds what is added later to it' do
      session.visit '/files/b.png'
      expect(session.evaluate_script('[document.images[0].naturalWidth, getComputedStyle(document.images[0]).display]')).to eq([168, 'block'])
      expect(session.evaluate_async_script(<<~JS)).to eq('error')
        const image = new Image();
        image.onload = image.onerror = (e) => arguments[0](e.type);
        image.src = '/files/c.png';
      JS
    end
  end

  it 'shows a player for an audio or a video' do
    session.visit '/files/a.mp3'
    expect(session.evaluate_script("[document.querySelector('video[controls] > source').src, document.contentType]")).to eq(%w[http://www.example.com/files/a.mp3 audio/mpeg])
  end

  # (…Firefox's, as HTML has it; Chrome asks for an audio or a video once more)
  it 'asks for its media no second time, whatever came' do
    %w[/broken /files/a.mp3].each do |path|
      requests.clear
      session.visit path
      session.evaluate_async_script('setTimeout(arguments[0], 50)')
      expect(requests).to eq([path])
    end
  end

  it 'has a broken image for bytes of none' do
    session.visit '/broken'
    expect(session.evaluate_script('[document.images.length, document.images[0].naturalWidth, document.title]')).to eq([1, 0, ''])
  end
end

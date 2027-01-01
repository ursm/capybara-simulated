# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A document's last modified time is the one its response's Last-Modified header gives (HTML "initialize the document
# object"), else the current time (`document.lastModified`): the page's, a frame's and a pop-up's alike — an HTTP-date
# (RFC 9110 §5.6.7) in any of its three forms, or a date of another zone, the first of two fields — and none of a
# document no response made. (Chrome 158 and Firefox 162, measured 2026-12-10: a frame's and a pop-up's as the page's,
# the first of two fields, `+0100` and `PST` read; response_headers.rs `last_modified`.)
RSpec.describe 'document.lastModified' do
  let(:dates) do
    {
      'imf'     => 'Sun, 06 Nov 1994 08:49:37 GMT',
      'rfc850'  => 'Sunday, 06-Nov-94 08:49:37 GMT',
      'asctime' => 'Sun Nov  6 08:49:37 1994',
      'two'     => ['Sun, 06 Nov 1994 08:49:37 GMT', 'Mon, 07 Nov 1994 08:49:37 GMT'],
      'offset'  => 'Sun, 06 Nov 1994 09:49:37 +0100',
      'garbage' => 'yesterday'
    }
  end
  let(:time) { Time.utc(1994, 11, 6, 8, 49, 37).to_i * 1000 }

  let(:session) do
    simulated_session(lambda {|env|
      name = env['PATH_INFO'].delete_prefix('/')
      body = name == 'top' ? '<iframe src="/imf"></iframe><iframe srcdoc="x"></iframe>' : name
      headers = {'content-type' => 'text/html'}
      headers['last-modified'] = dates[name] if dates[name]
      headers.update('content-type' => 'text/xml', 'last-modified' => dates['imf']) if name == 'xml'
      [200, headers, [name == 'xml' ? '<x/>' : "<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
  end

  def last_modified(target = 'window')
    session.evaluate_script("new Date(#{target}.document.lastModified).getTime()")
  end

  %w[imf rfc850 asctime two offset].each do |name|
    it "is a page's #{name} Last-Modified" do
      session.visit "/#{name}"
      expect(last_modified).to eq(time)
    end
  end

  # (…one that is no HTTP-date the current time, as no header is — to the second `document.lastModified` gives)
  it 'is the current time for none, or for one that is no HTTP-date' do
    %w[garbage none].each do |name|
      session.visit "/#{name}"
      expect(last_modified).to be_within(5000).of(Time.now.to_i * 1000)
    end
  end

  it "is a frame's, and the current time for a srcdoc one's" do
    session.visit '/top'
    expect(last_modified('frames[0]')).to eq(time)
    expect(last_modified('frames[1]')).to be_within(5000).of(Time.now.to_i * 1000)
  end

  it "is an XMLHttpRequest's document's" do
    session.visit '/none'
    session.execute_script(<<~JS)
      const x = new XMLHttpRequest();
      x.open('GET', '/xml', false);
      x.send();
      window.held = {document: x.responseXML};
    JS
    expect(last_modified('held')).to eq(time)
  end

  it "is a pop-up's" do
    session.visit '/none'
    popup = session.window_opened_by { session.execute_script("window.open('/asctime')") }
    session.within_window(popup) do
      expect(last_modified).to eq(time)
    end
  end
end

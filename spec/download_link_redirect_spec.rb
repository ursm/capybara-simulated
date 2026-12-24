# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# A `download` link to the document's own origin that redirects to another's is followed there as a navigation, where HTML
# ("download the hyperlink") saves whatever the chain ends in: a cross-origin link's `download` counts for nothing, and
# neither does one that turns out cross-origin. Chrome 159 and Firefox 162, 2026-12-25.
RSpec.describe 'a download link redirected to another origin', :app_answers_every_host do
  around do |example|
    Dir.mktmpdir do |dir|
      before, ENV['CSIM_DOWNLOADS_DIR'] = ENV['CSIM_DOWNLOADS_DIR'], dir
      @dir = dir
      example.run
    ensure
      ENV['CSIM_DOWNLOADS_DIR'] = before
    end
  end

  let(:requests) { [] }
  let(:session) {
    simulated_session(lambda {|env|
      requests << [env['PATH_INFO'], env['HTTP_REFERER']]
      case env['PATH_INFO']
      when '/away' then [302, {'location' => 'http://other.test/file'}, []]
      when '/back' then [302, {'location' => 'http://other.test/home'}, []]
      when '/home' then [302, {'location' => 'http://www.example.com/file'}, []]
      when '/near' then [302, {'location' => '/file'}, []]
      when '/save' then [302, {'location' => 'http://other.test/attachment'}, []]
      when '/attachment' then [200, {'content-type' => 'text/plain', 'content-disposition' => 'attachment; filename="att.txt"'}, ['att']]
      when '/file' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>file']]
      else
        links = %w[away back near save].map {|to| "<a id=#{to} download=x.html href='/#{to}'>#{to}</a>" }.join
        [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{links}<a id=named target=f download href='/away'>named</a><iframe name=f></iframe>"]]
      end
    })
  }

  before do
    session.visit '/'
    requests.clear
  end

  def saved = Dir.children(@dir)

  it 'navigates to it, asked for once' do
    session.find('#away').click
    expect([session.current_url, session.text, saved]).to eq(['http://other.test/file', 'file', []])
    expect(requests).to eq([%w[/away http://www.example.com/], %w[/file http://www.example.com/]])
  end

  it "navigates where a later redirect is back in the document's origin" do
    session.find('#back').click
    expect([session.current_url, saved]).to eq(['http://www.example.com/file', []])
  end

  it "navigates the link's own document, whatever its target" do
    session.find('#named').click
    expect(session.current_url).to eq('http://other.test/file')
  end

  it 'saves what is an attachment there, and what stays in the origin' do
    session.find('#save').click
    session.find('#near').click
    expect([session.current_path, saved.sort]).to eq(['/', %w[att.txt x.html]])
  end
end

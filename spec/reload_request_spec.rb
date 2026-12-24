# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/https_app_host'
require_relative 'support/every_host_local'

# A reload's request is made by the document it reloads where the page asks for it (`location.reload()`: HTML "apply
# the history step", no source snapshot given — the navigable's active document's is its fetch client), its
# re-post's Origin that document's, one of an opaque origin cross-site (Chrome, measured 2026-10-30) — and by none where
# the user does (the driver's `refresh`): `none`, as a visit is, a re-post's Origin the one it was first sent with. The
# Sec-Fetch-Site of the page's is measured from the initiator origin its entry's document state keeps, though ("create
# navigation params by fetching"): `cross-site` where another site's page led to it, a traversal a script asks for alike
# (Firefox 162, WPT history-traversal/document-state; Chrome 159 sends `same-origin`, measured 2026-12-24), and from the
# document where it keeps none, the user's visit having made it.
RSpec.describe 'the request a reload makes', :https do
  let(:seen) { [] }
  let(:session) {
    seen = self.seen
    every_host_local {
      simulated_session(lambda {|env|
        req = Rack::Request.new(env)
        seen << [req.request_method, req.path, env['HTTP_SEC_FETCH_SITE'], env['HTTP_ORIGIN']] unless req.path == '/form'
        headers = {'content-type' => 'text/html'}
        headers['content-security-policy'] = 'sandbox allow-scripts' if req.path == '/boxed'
        next [200, headers, ['<!DOCTYPE html><meta charset=utf-8><iframe src="https://other.test/framed"></iframe>']] if req.path == '/framing'

        page = '<!DOCTYPE html><meta charset=utf-8><body><form action="https://www.example.com/r" method="post"><button>go</button></form>'
        [200, headers, [page]]
      })
    }
  }

  def reload_by_page
    session.execute_script('location.reload()')
    session.evaluate_script('1')
  end

  it "is the page's own where the page asks for it, the user's where the user does" do
    session.visit '/r'
    reload_by_page
    session.refresh
    session.click_button 'go'
    reload_by_page
    session.refresh
    expect(seen).to eq([
      ['GET', '/r', 'none', nil],
      ['GET', '/r', 'same-origin', nil],
      ['GET', '/r', 'none', nil],
      ['POST', '/r', 'same-origin', 'https://www.example.com'],
      ['POST', '/r', 'same-origin', 'https://www.example.com'],
      ['POST', '/r', 'none', 'https://www.example.com']
    ])
  end

  it "is still cross-site after another site's form led to it" do
    session.visit 'https://other.test/form'
    session.click_button 'go'
    reload_by_page
    session.refresh
    expect(seen).to eq([
      ['POST', '/r', 'cross-site', 'https://other.test'],
      ['POST', '/r', 'cross-site', 'https://www.example.com'],
      ['POST', '/r', 'none', 'https://other.test']
    ])
  end

  it "is cross-site where a script goes back to a page another site's led to" do
    session.visit 'https://other.test/form'
    session.execute_script("location.href = 'https://www.example.com/r'")
    session.evaluate_script('1')
    session.execute_script("location.href = '/next'")
    session.evaluate_script('1')
    session.execute_script('history.back()')
    session.evaluate_script('1')
    expect(seen).to eq([
      ['GET', '/r', 'cross-site', nil],
      ['GET', '/next', 'same-origin', nil],
      ['GET', '/r', 'cross-site', nil]
    ])
  end

  # (…and so is that of a frame's entry the page made again takes up, not from the page its container is in: Chrome,
  # Firefox)
  it "is measured from the frame's own document where a page gone back to takes its frame up" do
    session.visit '/framing'
    session.within_frame(0) { session.execute_script("location.href = '/within'") }
    session.within_frame(0) { session.evaluate_script('1') }
    session.visit '/next'
    session.go_back
    session.within_frame(0) { session.evaluate_script('1') }
    expect(seen.select {|_, path| path == '/within' }).to eq([['GET', '/within', 'same-origin', nil]] * 2)
  end

  # (…a sandboxed page's of no site at all, as each of its navigations is)
  it 'is cross-site where the page is of an opaque origin' do
    session.visit '/boxed'
    reload_by_page
    session.execute_script("location.href = '/next'")
    session.evaluate_script('1')
    expect(seen).to eq([
      ['GET', '/boxed', 'none', nil],
      ['GET', '/boxed', 'cross-site', nil],
      ['GET', '/next', 'cross-site', nil]
    ])
  end
end

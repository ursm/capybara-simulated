# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require 'tmpdir'

# A form submits in its submission character encoding — `accept-charset`, else its document's encoding (HTML "picking
# an encoding for the form") — whichever path carries it: a top-level navigation the host encodes, or a named frame
# the page encodes. A character the encoding cannot encode is written `&#N;`, and a `_charset_` control names it.
RSpec.describe 'Form submission encoding' do
  def sjis(text) = text.encode('Shift_JIS').b

  def app(received, form)
    page = sjis(<<~HTML)
      <!DOCTYPE html><meta charset="shift_jis">
      #{form}
      <iframe name="f"></iframe>
    HTML
    lambda {|env|
      req = Rack::Request.new(env)
      if req.path == '/'
        [200, {'content-type' => 'text/html'}, [page]]
      else
        received << {path: req.path, query: env['QUERY_STRING'], type: env['CONTENT_TYPE'], body: (req.body&.read || '').b}
        [200, {'content-type' => 'text/html'}, ['<p>ok</p>']]
      end
    }
  end

  def fields = '<input name="名" value="あ&#128512;"><input type="hidden" name="_charset_"><button>go</button>'

  it 'encodes a GET query in the document encoding, top-level and into a frame' do
    received = []
    s = simulated_session(app(received, %(<form action="/top">#{fields}</form><form action="/frame" target="f">#{fields}</form>)))
    s.visit '/'
    s.all('button')[1].click
    s.all('button')[0].click
    expect(received.map { _1[:query] }).to eq(['%96%BC=%82%A0%26%23128512%3B&_charset_=Shift_JIS'] * 2)
  end

  it 'encodes urlencoded, text/plain and multipart bodies, the multipart name escaped' do
    received = []
    form = %(<form method="post" action="/u">#{fields}</form>) +
           %(<form method="post" action="/t" enctype="text/plain">#{fields}</form>) +
           %(<form method="post" action="/m" enctype="multipart/form-data"><input name='a"b' value="x">#{fields}</form>)
    s = simulated_session(app(received, form))
    3.times do |i|
      s.visit '/'
      s.all('button')[i].click
    end
    urlencoded, plain, multipart = received
    expect(urlencoded[:body]).to eq('%96%BC=%82%A0%26%23128512%3B&_charset_=Shift_JIS')
    expect([plain[:type], plain[:body]]).to eq(['text/plain', "\x96\xBC=\x82\xA0&#128512;\r\n_charset_=Shift_JIS\r\n".b])
    expect(multipart[:body]).to include(%(name="a%22b").b, %(name="\x96\xBC"\r\n\r\n\x82\xA0&#128512;).b)
  end

  it 'posts a legacy multipart body into a frame with the boundary it was written with' do
    received = []
    s = simulated_session(app(received, %(<form method="post" action="/m" target="f" enctype="multipart/form-data">#{fields}</form>)))
    s.visit '/'
    s.click_button 'go'
    boundary = received.first[:type][/boundary=(.+)/, 1]
    expect(received.first[:body]).to start_with("--#{boundary}\r\n".b)
  end

  it 'submits to the action attribute, whatever a control named `action` makes of the IDL attribute' do
    received = []
    form = %(<form method="post" action="/top"><input name="action" value="x"><button>top</button></form>) +
           %(<form method="post" action="/frame" target="f"><input name="action" value="y"><button>frame</button></form>)
    s = simulated_session(app(received, form))
    s.visit '/'
    s.click_button 'top'
    s.visit '/'
    s.click_button 'frame'
    expect(received.map { _1[:path] }).to eq(%w[/top /frame])
  end

  it "escapes a multipart filename's newlines without normalizing them, and submits `replacement` as UTF-8" do
    received = []
    form = %(<form method="post" action="/m" enctype="multipart/form-data" accept-charset="iso-2022-kr">) +
           %(<input type="file" name="f"><input type="hidden" name="_charset_"><button>go</button></form>)
    s = simulated_session(app(received, form))
    s.visit '/'
    s.execute_script(<<~'JS')
      const dt = new DataTransfer();
      dt.items.add(new File(['x'], 'a\nb\r.txt'));
      document.querySelector('input[type=file]').files = dt.files;
    JS
    s.click_button 'go'
    expect(received.first[:body]).to include('filename="a%0Ab%0D.txt"'.b, %(name="_charset_"\r\n\r\nUTF-8).b)
  end

  # A file control with no file picked submits an empty file entry — no filename, no bytes, its type
  # application/octet-stream (HTML "constructing the entry list").
  it 'submits an empty file entry as an application/octet-stream part' do
    received = []
    s = simulated_session(app(received, '<form action="/mp" method="post" enctype="multipart/form-data"><input type="file" name="up"><button>go</button></form>'))
    s.visit '/'
    s.find('button').click
    body = received.first[:body]
    expect(body).to include(%(Content-Disposition: form-data; name="up"; filename=""\r\nContent-Type: application/octet-stream\r\n\r\n\r\n))
  end

  # A form submitted as anything but multipart sends a file entry's filename alone: it reads no file, so one deleted
  # since it was picked submits all the same.
  it "submits a picked file's name, not its bytes, where the enctype is not multipart" do
    received = []
    s = simulated_session(app(received, '<form action="/get"><input type="file" name="up"><button>go</button></form>'))
    s.visit '/'
    Dir.mktmpdir do |dir|
      path = File.join(dir, 'gone.txt')
      File.write(path, 'x')
      s.attach_file('up', path)
      File.delete(path)
      s.find('button').click
    end
    expect(received.first[:query]).to eq('up=gone.txt')
  end

  # A picked file's name is text: a path of raw bytes is read as the UTF-8 the file system names it in, a byte that is
  # none a U+FFFD.
  it "names a picked file of a raw-byte path by its bytes' UTF-8" do
    received = []
    s = simulated_session(app(received, '<form action="/get"><input type="file" name="up"><button>go</button></form>'))
    s.visit '/'
    Dir.mktmpdir do |dir|
      name = lambda {|path|
        File.write(path, 'x')
        s.attach_file('up', path)
        s.evaluate_script('document.querySelector("input").files[0].name')
      }
      expect(name.call(File.join(dir.b, "\xC3\xA9t\xE9.txt".b))).to eq("\u00E9t\uFFFD.txt")
      # (…a text path whose bytes are no UTF-8 alike)
      expect(name.call(File.join(dir, "\xE9b.txt".dup.force_encoding('UTF-8')))).to eq("\uFFFDb.txt")
    end
  end

  # A multipart body carries a picked file's bytes, into a named frame too (the page's request, its bytes read only
  # there); a file gone since it was picked fails the submission, on either path, as Chrome's upload does; an action
  # that is no URL submits nothing (HTML "submit" step 14).
  it 'uploads a picked file into a named frame, fails on one deleted, and submits nothing to an action that is no URL' do
    received = []
    form = <<~HTML
      <form id="nf" action="/nf" method="post" enctype="multipart/form-data" target="f"><input type="file" name="up"></form>
      <form id="tf" action="/top" method="post" enctype="multipart/form-data"><input type="file" name="up"></form>
      <form id="bad" action="http://[x"><input name="a" value="1"></form>
    HTML
    s = simulated_session(app(received, form))
    s.visit '/'
    Dir.mktmpdir do |dir|
      path = File.join(dir, 'up.txt')
      File.write(path, 'bytes!')
      s.find('#nf input').set(path)
      s.execute_script('nf.requestSubmit()')
      s.within_frame('f') { expect(s).to have_text('ok') }
      expect(received.first[:body]).to include(%(filename="up.txt"\r\nContent-Type: text/plain\r\n\r\nbytes!\r\n))
      s.find('#tf input').set(path)
      s.find('#nf input').set(path)
      File.delete(path)
      expect { s.execute_script('tf.requestSubmit()') }.to raise_error(IOError, /up\.txt/)
      # (…into a named frame alike: nothing posted, the frame left with no document of the response)
      s.execute_script('nf.requestSubmit()')
      s.within_frame('f') { expect(s).to have_no_text('ok') }
    end
    s.execute_script('bad.requestSubmit()')
    expect(received.size).to eq(1)
  end

  # …and into a new window, which is made as the form is submitted: the request is made first, so the failure reaches the
  # command that submitted the form — a click, as for a form of the page's own — and no window is left behind, with its
  # opener or without.
  it 'fails a submission into a new window on a deleted file, making no window' do
    forms = {
      'blank'  => 'target="_blank"',
      'opener' => 'target="_blank" rel="opener"',
      'self'   => ''
    }
    markup = forms.map {|id, attributes|
      %(<form id="#{id}" action="/top" method="post" enctype="multipart/form-data" #{attributes}><input type="file" name="up"><button>#{id}</button></form>)
    }
    received = []
    s = simulated_session(app(received, markup.join))
    s.visit '/'
    Dir.mktmpdir do |dir|
      forms.each_key do |id|
        path = File.join(dir, "#{id}.txt")
        File.write(path, 'bytes!')
        s.find("##{id} input").set(path)
        File.delete(path)
        expect { s.click_button(id) }.to raise_error(IOError, /#{id}\.txt/)
        expect(s.windows.size).to eq(1)
      end
      # (…and the session goes on: the next one, its file there, opens its window)
      path = File.join(dir, 'kept.txt')
      File.write(path, 'bytes!')
      s.find('#opener input').set(path)
      window = s.window_opened_by { s.click_button('opener') }
      s.within_window(window) { expect(s).to have_text('ok') }
    end
    expect(received.size).to eq(1)
  end
end

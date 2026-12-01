# HTTP helper: redirects are followed, "304 Not Modified" is returned as is (it has no Location).
# Run: ruby test/http_test.rb   (local test server only)
require 'webrick'
require_relative '../lib/util'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end

server = WEBrick::HTTPServer.new(Port: 0, BindAddress: '127.0.0.1', Logger: WEBrick::Log.new(File::NULL), AccessLog: [])
port = server.config[:Port]
server.mount_proc('/feed') do |req, res|
  if req['If-None-Match'] == '"v1"'
    res.status = 304
  else
    res['ETag'] = '"v1"'
    res.body = '<rss><item><title>x</title></item></rss>'
  end
end
server.mount_proc('/old') { |_, res| res.set_redirect(WEBrick::HTTPStatus::MovedPermanently, '/feed') }
Thread.new { server.start }

base = "http://127.0.0.1:#{port}"
code, body, headers = Lab::Http.request(:get, "#{base}/feed")
check 'first download returns 200 with the feed', code == 200 && body.include?('<rss>') && headers['etag'] == ['"v1"']
code, body = Lab::Http.request(:get, "#{base}/feed", headers: { 'If-None-Match' => '"v1"' })
check 'unchanged feed returns 304 without an error', code == 304 && body.empty?
code, body = Lab::Http.request(:get, "#{base}/old")
check 'redirect is followed', code == 200 && body.include?('<rss>')

server.shutdown
puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)

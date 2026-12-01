# Login for the home network: password hashing, sessions, lockout, and the real server's access rules
# (this Mac: no login; any other address: login page / 401; access settings only on the Mac).
# Run: ruby test/auth_test.rb   (temporary data folder, test ports 4690/4691, no background jobs)
require 'tmpdir'
require 'net/http'
require 'openssl'
ENV['NEWSLAB_DATA'] = Dir.mktmpdir('newslab-auth-test')
require_relative '../lib/util'
require_relative '../lib/store'
require_relative '../lib/auth'
require_relative '../lib/tls'

$fail = 0
def check(name, cond)
  puts "#{cond ? 'PASS' : 'FAIL'}  #{name}"
  $fail += 1 unless cond
end

def raises
  yield
  nil
rescue StandardError => e
  e.message
end
Lab::Log.define_singleton_method(:info) { |*_| }

# ---------------------------------------------------------------- unit: password and sessions
store = Lab::Store.new
auth = Lab::Auth.new(store, path: File.join(ENV['NEWSLAB_DATA'], 's.json'))
check 'no password at first', !auth.password_set?
check 'short password rejected', raises { auth.set_password!('short', 'short') }.to_s.include?('8')
check 'different passwords rejected', raises { auth.set_password!('correct horse', 'correct house') }.to_s.include?('не совпадают')
auth.set_password!('correct horse 42', 'correct horse 42')
cfg_file = File.read(File.join(ENV['NEWSLAB_DATA'], 'config.json'))
check 'password itself is not stored, only a salted PBKDF2 hash', !cfg_file.include?('correct horse') && store.config['auth_hash'].start_with?('pbkdf2-sha256$200000$')
check 'right password verifies, wrong does not', auth.verify('correct horse 42') && !auth.verify('correct horse 43')

token = auth.login('correct horse 42', '192.168.1.20', 'iPhone')
check 'login gives a session token', token.to_s.size >= 40 && auth.valid?(token)
sess_file = File.read(File.join(ENV['NEWSLAB_DATA'], 's.json'))
check 'sessions file keeps only a hash of the token (and is private)', !sess_file.include?(token) && (File.stat(File.join(ENV['NEWSLAB_DATA'], 's.json')).mode & 0o077).zero?
check 'unknown token is not valid', !auth.valid?('nope') && !auth.valid?(nil)

4.times { |i| check "wrong password #{i + 1} tells how many tries are left", raises { auth.login('bad', '10.0.0.9', 'x') }.to_s.include?((4 - i).to_s) }
locked = raises { auth.login('bad', '10.0.0.9', 'x') }
check '5th wrong password locks this address', locked.to_s.include?('мин')
check 'even the right password waits while locked', raises { auth.login('correct horse 42', '10.0.0.9', 'x') }.to_s.include?('мин')
check 'other addresses are not locked', auth.login('correct horse 42', '10.0.0.10', 'x').is_a?(String)

auth.logout(token)
check 'logout ends the session', !auth.valid?(token)
t2 = auth.login('correct horse 42', '192.168.1.20', 'iPhone')
auth.set_password!('new password 77', 'new password 77')
check 'a new password logs every device out', !auth.valid?(t2) && auth.sessions.empty?
t3 = auth.login('new password 77', '192.168.1.20', 'iPhone')
store2 = auth.instance_variable_get(:@sessions)
store2.each_value { |s| s['created'] -= 31 * 86_400 }
check 'sessions expire after 30 days', !auth.valid?(t3)

check 'only this Mac counts as local', Lab::Auth.local?('127.0.0.1') && Lab::Auth.local?('::1') && !Lab::Auth.local?('192.168.1.20')

# ---------------------------------------------------------------- the real server
lan_ip = Lab::TLS.local_ips.first
if lan_ip.nil?
  puts 'SKIP  server checks: this Mac has no network address right now'
else
  data = Dir.mktmpdir('newslab-auth-server')
  env = { 'NEWSLAB_DATA' => data, 'PORT' => '4690', 'LAN_PORT' => '4691', 'NEWSLAB_NO_WORKERS' => '1', 'RUBYOPT' => '-EUTF-8' }
  pid = Process.spawn(env, '/usr/bin/ruby', File.expand_path('../server.rb', __dir__), out: File::NULL, err: File::NULL)
  begin
    up = false
    60.times { up = (Net::HTTP.get_response(URI('http://127.0.0.1:4690/api/auth/state')) rescue nil); break if up; sleep 0.25 }
    local = lambda do |method, path, body = nil|
      http = Net::HTTP.new('127.0.0.1', 4690)
      req = method == :post ? Net::HTTP::Post.new(path, 'Content-Type' => 'application/json') : Net::HTTP::Get.new(path)
      req.body = JSON.generate(body) if body
      http.request(req)
    end
    check 'server started', up
    check 'this Mac opens the app without a password', local.call(:get, '/trade').code == '200' && local.call(:get, '/api/mt/account').code == '200'
    check 'home-network access cannot be enabled without a password', JSON.parse(local.call(:post, '/api/auth/lan', 'enable' => true).body)['error'].to_s.include?('пароль')
    check 'password is set from the Mac', local.call(:post, '/api/auth/password', 'password' => 'phone pass 123', 'confirm' => 'phone pass 123').code == '200'
    check 'settings never return the password hash', !local.call(:get, '/api/settings').body.include?('auth_hash')
    check 'enable home-network HTTPS', local.call(:post, '/api/auth/lan', 'enable' => true).code == '200'
    st = JSON.parse(local.call(:get, '/api/auth/status').body)
    check 'status shows running, phone address and certificate fingerprint', st['running'] && st['urls'].any? { |u| u.include?(lan_ip) } && st['fingerprint'].to_s.count(':') == 31

    # "phone": connect to the Mac's network address, not localhost
    phone = Net::HTTP.new(lan_ip, 4691)
    phone.use_ssl = true
    phone.verify_mode = OpenSSL::SSL::VERIFY_PEER
    tls_err = raises { phone.start { |h| h.get('/login') } }
    check 'certificate is self-made (an unknown device would be warned)', tls_err.to_s =~ /certificate verify failed|self.signed/i
    phone = Net::HTTP.new(lan_ip, 4691)
    phone.use_ssl = true
    ca = OpenSSL::X509::Certificate.new(File.read(File.join(data, 'tls', 'ca.pem')))
    check 'root certificate is offered for download (no secret in it)', OpenSSL::X509::Certificate.new(local.call(:get, '/w1sslock-ca.crt').body).to_pem == ca.to_pem
    check 'private keys are readable only by you', %w[key.pem ca-key.pem].all? { |f| (File.stat(File.join(data, 'tls', f)).mode & 0o077).zero? }
    store_x = OpenSSL::X509::Store.new
    store_x.add_cert(ca)
    phone.cert_store = store_x
    phone.verify_mode = OpenSSL::SSL::VERIFY_PEER
    phone.start do |h|
      check 'certificate is valid for the Mac network address (after the user trusts it)', h.get('/login').code == '200'
      r = h.get('/trade')
      check 'phone without login is sent to the login page', r.code == '303' && URI(r['location']).path == '/login' && URI(r['location']).host == lan_ip
      check 'phone API without login gets 401', h.get('/api/mt/account').code == '401' && h.get('/api/finance').code == '401'
      check 'phone cannot open access settings', h.get('/api/auth/status').code == '401'
      bad = Net::HTTP::Post.new('/api/login', 'Content-Type' => 'application/json')
      bad.body = JSON.generate('password' => 'wrong')
      check 'wrong password refused', h.request(bad).code == '400'
      ok = Net::HTTP::Post.new('/api/login', 'Content-Type' => 'application/json')
      ok.body = JSON.generate('password' => 'phone pass 123')
      resp = h.request(ok)
      cookie = resp['set-cookie'].to_s
      check 'login sets a HttpOnly, Secure, SameSite=Strict cookie', resp.code == '200' && cookie.include?('HttpOnly') && cookie.include?('Secure') && cookie.include?('SameSite=Strict')
      sc = cookie.split(';').first
      get = ->(p) { h.request(Net::HTTP::Get.new(p, 'Cookie' => sc)) }
      check 'with the session the phone opens the terminal and account', get.call('/trade').code == '200' && get.call('/api/mt/account').code == '200'
      check 'security headers are sent', get.call('/trade')['x-frame-options'] == 'DENY'
      check 'even logged in, the phone cannot change access settings', JSON.parse(h.request(Net::HTTP::Post.new('/api/auth/revoke', 'Cookie' => sc, 'Content-Type' => 'application/json')).body)['error'].to_s.include?('Mac')
      lo = h.request(Net::HTTP::Post.new('/api/logout', 'Cookie' => sc))
      check 'logout works', lo.code == '200' && get.call('/api/mt/account').code == '401'
    end
    check 'disable home-network access', local.call(:post, '/api/auth/lan', 'enable' => false).code == '200'
    closed = raises { Net::HTTP.new(lan_ip, 4691).tap { |x| x.use_ssl = true; x.open_timeout = 2; x.verify_mode = OpenSSL::SSL::VERIFY_NONE }.start { |h| h.get('/login') } }
    check 'after switching off nothing listens on the network port', closed.to_s =~ /refused|reset|timed? ?out/i
  ensure
    Process.kill('TERM', pid) rescue nil
    Process.wait(pid) rescue nil
  end
end

puts $fail.zero? ? "\nALL PASSED" : "\n#{$fail} FAILED"
exit($fail.zero? ? 0 : 1)

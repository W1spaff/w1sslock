# Login for access from other devices (phone on the home Wi-Fi). Requests from this Mac itself need no login.
#
# - The password is never stored: only a PBKDF2-HMAC-SHA256 hash with a random salt (200 000 rounds) in data/config.json.
# - A login gives a random session token in an HttpOnly, Secure, SameSite=Strict cookie; only the token's SHA-256 is
#   stored (data/sessions.json, chmod 600), so a copy of the file cannot be used to log in. Sessions last 30 days.
# - 5 wrong passwords from one address lock that address for 15 minutes.
require 'openssl'
require 'securerandom'
require 'digest'
require 'json'
require 'time'

module Lab
  class Auth
    ITERATIONS = 200_000
    MIN_LENGTH = 8
    SESSION_DAYS = 30
    MAX_FAILS = 5
    LOCK_MINUTES = 15
    COOKIE = 'nl_session'

    def initialize(store, path: nil)
      @store = store
      @path = path || File.join(DATA_DIR, 'sessions.json')
      @lock = Mutex.new
      @fails = {} # ip => [times]
      @sessions = load
    end

    def self.local?(ip)
      %w[127.0.0.1 ::1 ::ffff:127.0.0.1].include?(ip.to_s)
    end

    def password_set?
      @store.config['auth_hash'].to_s.start_with?('pbkdf2-sha256$')
    end

    def set_password!(password, confirm)
      pw = password.to_s
      raise Lab.t('Пароль должен быть не короче {n} символов', n: MIN_LENGTH) if pw.length < MIN_LENGTH
      raise Lab.t('Пароли не совпадают') unless pw == confirm.to_s
      salt = SecureRandom.hex(16)
      @store.update_config('auth_hash' => "pbkdf2-sha256$#{ITERATIONS}$#{salt}$#{digest(pw, salt, ITERATIONS)}")
      revoke_all! # a new password logs every device out
      true
    end

    # => session token, or raises with a message for the login page
    def login(password, ip, agent)
      raise Lab.t('Пароль ещё не задан — задайте его в Настройках на Mac') unless password_set?
      wait = locked_for(ip)
      raise Lab.t('Слишком много попыток. Попробуйте через {m} мин', m: wait) if wait
      unless verify(password.to_s)
        left = fail!(ip)
        raise(left.positive? ? Lab.t('Неверный пароль. Осталось попыток: {n}', n: left) : Lab.t('Слишком много попыток. Попробуйте через {m} мин', m: LOCK_MINUTES))
      end
      @lock.synchronize { @fails.delete(ip) }
      token = SecureRandom.urlsafe_base64(32)
      @lock.synchronize do
        @sessions[sha(token)] = { 'created' => Time.now.to_i, 'last' => Time.now.to_i, 'ip' => ip.to_s, 'agent' => agent.to_s[0, 160] }
        save
      end
      Log.info(Lab.t('Вход с устройства {ip}', ip: ip))
      token
    end

    def valid?(token)
      return false if token.to_s.empty?
      key = sha(token)
      @lock.synchronize do
        s = @sessions[key]
        return false unless s
        if Time.now.to_i - s['created'] > SESSION_DAYS * 86_400
          @sessions.delete(key)
          save
          return false
        end
        if Time.now.to_i - s['last'] > 300
          s['last'] = Time.now.to_i
          save
        end
        true
      end
    end

    def logout(token)
      @lock.synchronize { save if @sessions.delete(sha(token.to_s)) }
    end

    def revoke_all!
      @lock.synchronize do
        @sessions.clear
        save
      end
    end

    def sessions
      @lock.synchronize { @sessions.values.map { |s| s.merge('created' => Time.at(s['created']).utc.iso8601, 'last' => Time.at(s['last']).utc.iso8601) } }
    end

    def verify(password)
      algo, iter, salt, hash = @store.config['auth_hash'].to_s.split('$')
      return false unless algo == 'pbkdf2-sha256' && hash
      secure_eq(digest(password, salt, iter.to_i), hash)
    end

    private

    def digest(pw, salt, iter)
      OpenSSL::PKCS5.pbkdf2_hmac(pw, salt, iter, 32, OpenSSL::Digest.new('SHA256')).unpack1('H*')
    end

    def secure_eq(a, b)
      return false unless a.bytesize == b.bytesize
      r = 0
      a.bytes.zip(b.bytes) { |x, y| r |= x ^ y }
      r.zero?
    end

    def sha(token)
      Digest::SHA256.hexdigest(token.to_s)
    end

    def fail!(ip)
      @lock.synchronize do
        list = (@fails[ip] ||= []).select { |t| Time.now - t < LOCK_MINUTES * 60 }
        list << Time.now
        @fails[ip] = list
        Log.info(Lab.t('Неудачная попытка входа с {ip}', ip: ip))
        MAX_FAILS - list.size
      end
    end

    def locked_for(ip)
      @lock.synchronize do
        list = (@fails[ip] || []).select { |t| Time.now - t < LOCK_MINUTES * 60 }
        @fails[ip] = list
        return nil if list.size < MAX_FAILS
        ((LOCK_MINUTES * 60 - (Time.now - list.first)) / 60.0).ceil
      end
    end

    def load
      File.exist?(@path) ? JSON.parse(File.read(@path)) : {}
    rescue StandardError
      {}
    end

    def save
      File.write(@path, JSON.generate(@sessions))
      File.chmod(0o600, @path)
    end
  end
end

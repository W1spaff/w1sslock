# Own HTTPS certificate for access from the home network, so the password and bank data never travel in clear text.
# Self-signed (no outside service): the phone shows a warning the first time; compare the fingerprint shown in
# Settings on the Mac with the one the phone shows. Kept in data/tls/ (private key chmod 600), renewed when the
# Mac's network address changes or less than 30 days remain.
require 'openssl'
require 'socket'
require 'fileutils'

module Lab
  module TLS
    module_function

    def dir
      File.join(DATA_DIR, 'tls')
    end

    def local_ips
      Socket.ip_address_list.select { |a| a.ipv4? && !a.ipv4_loopback? && (a.ipv4_private? || a.ip_address.start_with?('100.')) }.map(&:ip_address).uniq
    end

    def host_name
      n = `scutil --get LocalHostName 2>/dev/null`.strip
      n.empty? ? Socket.gethostname.sub(/\.local\z/, '') : n
    rescue StandardError
      Socket.gethostname
    end

    # Own root certificate (made once, 10 years). Installing it on the phone removes the warning for good.
    # => [ca_cert, ca_key]
    def ensure_ca
      FileUtils.mkdir_p(dir)
      cert_path = File.join(dir, 'ca.pem')
      key_path = File.join(dir, 'ca-key.pem')
      if File.exist?(cert_path) && File.exist?(key_path)
        ca = OpenSSL::X509::Certificate.new(File.read(cert_path))
        return [ca, OpenSSL::PKey::RSA.new(File.read(key_path))] if ca.not_after - Time.now > 60 * 86_400
      end
      key = OpenSSL::PKey::RSA.new(2048)
      ca = OpenSSL::X509::Certificate.new
      ca.version = 2
      ca.serial = OpenSSL::BN.rand(64)
      ca.subject = ca.issuer = OpenSSL::X509::Name.parse("/CN=W1ssLock root #{host_name}/O=W1ssLock (this Mac)")
      ca.public_key = key.public_key
      ca.not_before = Time.now - 60
      ca.not_after = Time.now + 3650 * 86_400
      ef = OpenSSL::X509::ExtensionFactory.new
      ef.subject_certificate = ef.issuer_certificate = ca
      ca.add_extension(ef.create_extension('basicConstraints', 'CA:TRUE,pathlen:0', true))
      ca.add_extension(ef.create_extension('keyUsage', 'keyCertSign,cRLSign', true))
      ca.add_extension(ef.create_extension('subjectKeyIdentifier', 'hash'))
      ca.sign(key, OpenSSL::Digest.new('SHA256'))
      File.write(key_path, key.to_pem)
      File.chmod(0o600, key_path)
      File.write(cert_path, ca.to_pem)
      [ca, key]
    end

    def ca_pem
      ensure_ca[0].to_pem
    end

    # Server certificate signed by the root above; renewed when the network address changes or it nears expiry.
    # => [cert, key]
    def ensure_cert
      ca, ca_key = ensure_ca
      cert_path = File.join(dir, 'cert.pem')
      key_path = File.join(dir, 'key.pem')
      ips = local_ips
      if File.exist?(cert_path) && File.exist?(key_path)
        cert = OpenSSL::X509::Certificate.new(File.read(cert_path))
        key = OpenSSL::PKey::RSA.new(File.read(key_path))
        san = cert.extensions.find { |e| e.oid == 'subjectAltName' }&.value.to_s
        fresh = cert.not_after - Time.now > 30 * 86_400
        return [cert, key] if fresh && cert.verify(ca.public_key) && ips.all? { |ip| san.include?(ip) }
      end
      key = OpenSSL::PKey::RSA.new(2048)
      cert = OpenSSL::X509::Certificate.new
      cert.version = 2
      cert.serial = OpenSSL::BN.rand(64)
      cert.subject = OpenSSL::X509::Name.parse("/CN=#{host_name}.local/O=W1ssLock (this Mac)")
      cert.issuer = ca.subject
      cert.public_key = key.public_key
      cert.not_before = Time.now - 60
      cert.not_after = Time.now + 397 * 86_400 # phones refuse longer-lived server certificates
      ef = OpenSSL::X509::ExtensionFactory.new
      ef.subject_certificate = cert
      ef.issuer_certificate = ca
      alt = (['DNS:localhost', "DNS:#{host_name}.local", 'IP:127.0.0.1'] + ips.map { |ip| "IP:#{ip}" }).join(',')
      cert.add_extension(ef.create_extension('basicConstraints', 'CA:FALSE', true))
      cert.add_extension(ef.create_extension('keyUsage', 'digitalSignature,keyEncipherment', true))
      cert.add_extension(ef.create_extension('extendedKeyUsage', 'serverAuth'))
      cert.add_extension(ef.create_extension('subjectAltName', alt))
      cert.add_extension(ef.create_extension('authorityKeyIdentifier', 'keyid:always'))
      cert.sign(ca_key, OpenSSL::Digest.new('SHA256'))
      File.write(key_path, key.to_pem)
      File.chmod(0o600, key_path)
      File.write(cert_path, cert.to_pem)
      Log.info(Lab.t('Создан сертификат HTTPS для домашней сети'))
      [cert, key]
    end

    def fingerprint(cert)
      OpenSSL::Digest::SHA256.hexdigest(cert.to_der).upcase.scan(/../).join(':')
    end
  end
end

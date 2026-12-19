#!/bin/sh
# Invoked in a fresh, private directory. No host keychain or system CA changes.
set -eu
umask 077
cat > extensions <<'EOF'
[req]
distinguished_name = dn
[dn]
[ca]
basicConstraints = critical,CA:true
keyUsage = critical,keyCertSign,cRLSign
[server]
basicConstraints = critical,CA:false
subjectAltName = IP:127.0.0.1,DNS:localhost
extendedKeyUsage = serverAuth
keyUsage = digitalSignature,keyEncipherment
EOF
openssl req -new -x509 -newkey rsa:2048 -nodes -days 3650 -sha256 \
    -subj '/CN=Local development CA' -keyout ca.key -out ca.pem \
    -config extensions -extensions ca
openssl req -new -newkey rsa:2048 -nodes -subj '/CN=localhost' \
    -keyout server.key -out server.csr -config extensions
openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial \
    -extfile extensions -extensions server -sha256 -days 825 -out server.crt
openssl verify -CAfile ca.pem server.crt
rm ca.key ca.srl server.csr extensions

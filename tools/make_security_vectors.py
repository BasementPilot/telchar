"""Generates test vectors for decryption with old ciphers, RSA encryption and
the agreement on keys with elliptic curves: tests/fixtures/crypto/legacy.txt,
rsa-encryption.txt, ecdh.txt.

Development tool, not part of the build. Uses the `cryptography` package and
the OpenSSL command line with its legacy provider. The keys are worthless.

Run from the repository root: python -I tools/make_security_vectors.py
"""
import random
import subprocess

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec, padding, rsa

OUT = "tests/fixtures/crypto/"
random.seed(35)


def some(length):
    return bytes(random.randrange(256) for _ in range(length))


def write(name, lines):
    with open(OUT + name, "w", newline="\n") as f:
        f.write("\n".join(lines) + "\n")


def encrypt(cipher, key, iv, data):
    command = ["openssl", "enc", "-" + cipher, "-K", key.hex(), "-iv", iv.hex(), "-provider", "legacy", "-provider",
               "default"]
    return subprocess.run(command, input=data, capture_output=True, check=True).stdout


# cipher, key, initialization vector, plain data, encrypted data
lines = []
for cipher, size in [("des-cbc", 8), ("des-ede-cbc", 16), ("des-ede3-cbc", 24), ("rc2-cbc", 16), ("rc2-64-cbc", 8),
                     ("rc2-40-cbc", 5)]:
    for length in (1, 8, 29, 64):
        key, iv, data = some(size), some(8), some(length)
        lines.append(" ".join([cipher, key.hex(), iv.hex(), data.hex(), encrypt(cipher, key, iv, data).hex()]))
write("legacy.txt", lines)

# n, e, p, q, dp, dq, q^-1; then padding, message, encrypted message
key = rsa.generate_private_key(65537, 2048)
n = key.private_numbers()
numbers = [n.public_numbers.n, n.public_numbers.e, n.p, n.q, n.dmp1, n.dmq1, n.iqmp]
lines = ["key " + " ".join(v.to_bytes((v.bit_length() + 7) // 8, "big").hex() for v in numbers)]


def oaep(digest, mask):
    return padding.OAEP(padding.MGF1(mask), digest, None)


for label, scheme in [("pkcs1", padding.PKCS1v15()), ("oaep-sha1", oaep(hashes.SHA1(), hashes.SHA1())),
                      ("oaep-sha256", oaep(hashes.SHA256(), hashes.SHA256())),
                      ("oaep-sha512-sha1", oaep(hashes.SHA512(), hashes.SHA1()))]:
    for length in (1, 32):
        message = some(length)
        lines.append(" ".join([label, message.hex(), key.public_key().encrypt(message, scheme).hex()]))
write("rsa-encryption.txt", lines)

# number of the curve, private key, public key of the other, shared secret
lines = []
for i, curve in enumerate([ec.SECP256R1(), ec.SECP384R1(), ec.SECP521R1(), ec.BrainpoolP256R1(), ec.BrainpoolP384R1(),
                           ec.BrainpoolP512R1()]):
    own, other = ec.generate_private_key(curve), ec.generate_private_key(curve).public_key()
    point = other.public_bytes(serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)
    secret = own.private_numbers().private_value.to_bytes((curve.key_size + 7) // 8, "big")
    lines.append(" ".join([str(i), secret.hex(), point.hex(), own.exchange(ec.ECDH(), other).hex()]))
write("ecdh.txt", lines)

# BouncyCastle: only the X25519 and BLAKE2b classes are used; keep them reachable by name.
-keep class org.bouncycastle.crypto.digests.Blake2bDigest { *; }
-keep class org.bouncycastle.math.ec.rfc7748.** { *; }
-dontwarn org.bouncycastle.**

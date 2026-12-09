"""Makes the small audio fixtures the player tests decode: a 440 Hz tone, 1 second, mono, in
each format the window plays. Needs PyAV (`py -3.11 -m pip install av numpy`).

    py -3.11 crates/gui/tests/audio/make_fixtures.py crates/gui/tests/audio

tone_ropus.opus is made by ropus itself, not here: see `make_opus_fixture` in
crates/gui/src/audio/decode.rs (`cargo test -p chatcli-gui make_opus_fixture -- --ignored`).
tone_libopus.opus is made here with libopus, to check ropus reads what another encoder wrote.

tone_vorbis.ogg is not made here: PyAV's Vorbis encoder refuses to open (it is experimental in
FFmpeg). It is libvorbis through the vorbis_rs crate, from a throwaway Cargo program (vorbis_rs
0.5, `VorbisEncoderBuilder::new(44100, 1 channel, file)`, a 440 Hz sine of 44100 samples at
amplitude 0.4 fed to `encode_audio_block([&samples])`, then `finish()`), at the default quality.
"""
import os
import sys

import av
import numpy as np

out = sys.argv[1] if len(sys.argv) > 1 else "."
SECONDS = 1
TONE_HZ = 440


def tone(rate):
    t = np.arange(rate * SECONDS) / rate
    return (0.4 * np.sin(2 * np.pi * TONE_HZ * t) * 32767).astype(np.int16)


def strip_flac_padding(path):
    """FFmpeg reserves 8 KB of padding in a FLAC header: dropped, it is most of a short file."""
    data = open(path, "rb").read()
    pos, kept = 4, [data[:4]]
    while True:
        head = data[pos]
        size = int.from_bytes(data[pos + 1 : pos + 4], "big")
        block = data[pos : pos + 4 + size]
        if head & 0x7F != 1:
            kept.append(block)
        pos += 4 + size
        if head & 0x80:
            break
    kept[-1] = bytes([kept[-1][0] | 0x80]) + kept[-1][1:]
    open(path, "wb").write(b"".join(kept) + data[pos:])


def write(name, fmt, codec, rate, bit_rate=None, **options):
    path = os.path.join(out, name)
    container = av.open(path, "w", format=fmt)
    stream = container.add_stream(codec, rate=rate)
    stream.layout = "mono"
    if bit_rate:
        stream.bit_rate = bit_rate
    if options:
        stream.options = options
    frame = av.AudioFrame.from_ndarray(tone(rate).reshape(1, -1), format="s16", layout="mono")
    frame.sample_rate = rate
    resampler = av.AudioResampler(
        format=stream.codec_context.format.name, layout="mono", rate=rate
    )
    for f in resampler.resample(frame) + resampler.resample(None):
        for packet in stream.encode(f):
            container.mux(packet)
    for packet in stream.encode(None):
        container.mux(packet)
    container.close()
    if fmt == "flac":
        strip_flac_padding(path)
    print(name, os.path.getsize(path), "bytes")


write("tone.wav", "wav", "pcm_s16le", 4000)
write("tone.flac", "flac", "flac", 4000, compression_level="8")
write("tone.mp3", "mp3", "libmp3lame", 8000, bit_rate=16000)
write("tone.m4a", "ipod", "aac", 8000, bit_rate=16000)
write("tone_libopus.opus", "ogg", "libopus", 48000, bit_rate=16000)

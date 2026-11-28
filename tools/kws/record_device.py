"""連到亮亮的錄音埠（TCP 9000），把 16 kHz 16-bit 單聲道 PCM 存成 wav。
用法: record_device.py <裝置 IP> <秒數> <輸出.wav>"""
import socket, sys, time, wave

ip, secs, out = sys.argv[1], float(sys.argv[2]), sys.argv[3]
need = int(secs * 16000) * 2
buf = bytearray()
with socket.create_connection((ip, 9000), timeout=10) as s:
    print(f"已連上 {ip}:9000，錄 {secs:.0f} 秒", flush=True)
    t0 = time.time()
    while len(buf) < need:
        chunk = s.recv(8192)
        if not chunk:
            break
        buf += chunk
        if int(time.time() - t0) % 10 == 0 and len(buf) % 32000 < 8192:
            print(f"  {len(buf) / 32000:.0f} 秒", flush=True)
with wave.open(out, "wb") as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(16000)
    w.writeframes(bytes(buf[: len(buf) // 2 * 2]))
print(f"{out}: {len(buf) / 32000:.1f} 秒", flush=True)

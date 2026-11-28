"""重置 ESP32 (USB-Serial-JTAG) 後讀取序列埠 log。用法: serial_log.py <port> <秒數>"""
import sys, time, serial
port, secs = sys.argv[1], float(sys.argv[2])
s = serial.Serial(port, 115200, timeout=0.2)
# USB-Serial-JTAG 的重置序列: RTS 拉高、DTR 拉低後放開
s.dtr = False; s.rts = True; time.sleep(0.1); s.rts = False
end = time.time() + secs
while time.time() < end:
    d = s.read(4096)
    if d:
        sys.stdout.write(d.decode("utf-8", "replace")); sys.stdout.flush()

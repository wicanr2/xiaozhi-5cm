"""不重置裝置，只讀序列埠 log。用法: serial_monitor.py <port> <秒數>"""
import sys, time, serial
s = serial.Serial(port=None, baudrate=115200, timeout=0.2)
s.port = sys.argv[1]; s.dtr = False; s.rts = False
s.open()
end = time.time() + float(sys.argv[2])
while time.time() < end:
    d = s.read(4096)
    if d:
        sys.stdout.write(d.decode("utf-8", "replace")); sys.stdout.flush()

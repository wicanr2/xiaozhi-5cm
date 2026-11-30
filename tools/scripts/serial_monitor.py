"""不重置裝置，只讀序列埠 log。用法: serial_monitor.py <port> <秒數>"""
import sys, time, serial
# ESP32-C3 的 USB Serial/JTAG 在 RTS 高、DTR 低時重置晶片。開埠時 Linux 會把兩者都拉高，
# 若先放 DTR 會經過「RTS 高、DTR 低」而重置（實測 rst:0x15），所以先放 RTS 再放 DTR
s = serial.Serial(sys.argv[1], 115200, timeout=0.2)
s.rts = False
s.dtr = False
end = time.time() + float(sys.argv[2])
while time.time() < end:
    d = s.read(4096)
    if d:
        sys.stdout.write(d.decode("utf-8", "replace")); sys.stdout.flush()

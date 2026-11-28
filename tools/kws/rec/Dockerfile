# 錄音與資料前處理：透過主機 PulseAudio socket 錄筆電麥克風
FROM python:3.12-slim
RUN apt-get update && apt-get install -y --no-install-recommends pulseaudio-utils \
    && rm -rf /var/lib/apt/lists/*
RUN pip install --no-cache-dir numpy==2.3.5 soundfile==0.13.1
WORKDIR /work

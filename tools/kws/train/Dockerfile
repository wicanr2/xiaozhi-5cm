# 喚醒詞「你好亮亮」訓練環境：特徵（pymicro-features，TFLite Micro audio frontend）、Keras 訓練、int8 TFLite 匯出
# 建置: docker build -t xz5cm-kws-train:1 tools/kws/train
FROM python:3.12-slim@sha256:aa943ce411423c7582288f18707ff66eddcbaeb510502d747a72aeb34f30d159
COPY requirements.lock /tmp/requirements.lock
RUN pip install --no-cache-dir -r /tmp/requirements.lock && rm /tmp/requirements.lock
ENV TF_CPP_MIN_LOG_LEVEL=2 PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1
WORKDIR /work

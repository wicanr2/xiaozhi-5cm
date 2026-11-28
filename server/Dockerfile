# 上游官方映像加裝 OpenCC，供 patches/zhtw.py 把 bridge 送往裝置與 TTS 的文字轉成台灣繁體。
# 建置：docker compose -f server/docker-compose.yml build
FROM ghcr.io/xinnan-tech/xiaozhi-esp32-server:server_0.9.8

COPY requirements-zhtw.txt gen-simplified-chars.py /tmp/zhtw/
# 映像內 pip 預設指向 aliyun 鏡像，這裡改用 PyPI 官方索引並驗 hash。
# 接著用套件附的 opencc_dict 匯出 STCharacters，產生「只出現在簡體」的字表。
RUN pip install --no-cache-dir --require-hashes \
        --index-url https://pypi.org/simple \
        -r /tmp/zhtw/requirements-zhtw.txt \
    && OCC=$(python -c "import opencc, os; print(os.path.join(os.path.dirname(opencc.__file__), 'clib'))") \
    && "$OCC/bin/opencc_dict" -i "$OCC/share/opencc/STCharacters.ocd2" -o /tmp/zhtw/STCharacters.txt -f ocd2 -t text \
    && mkdir -p /opt/xz5cm \
    && python /tmp/zhtw/gen-simplified-chars.py /tmp/zhtw/STCharacters.txt /opt/xz5cm/simplified_chars.txt \
    && rm -rf /tmp/zhtw \
    && python -c "import opencc; print(opencc.OpenCC('s2twp').convert('软件信息'))"

idf_component_register(
    SRCS "xz_kws.cc"
    INCLUDE_DIRS "include"
    PRIV_REQUIRES espressif__esp-tflite-micro esphome__esp-micro-speech-features
)

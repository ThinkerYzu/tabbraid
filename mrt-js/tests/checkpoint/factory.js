(() => {
  let count, payload;
  return {
    update: function update() {
      return ++count + new Uint8Array(payload)[0];
    },
    bind(savedCount, savedPayload) {
      count = savedCount;
      payload = savedPayload;
    },
  };
})

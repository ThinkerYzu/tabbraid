(() => {
  let count, payload;
  return {
    function: function update(event) {
      const bytes = new Uint8Array(payload);
      const result = ++count + bytes[0];
      if (event) bytes[1] = result;
      return result;
    },
    bind(savedCount, savedPayload) {
      count = savedCount;
      payload = savedPayload;
    },
  };
})

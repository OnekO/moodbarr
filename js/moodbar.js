class Moodbar {
  constructor () {

  }

  // Read file as ArrayBuffer, something like res.arrayBuffer
  show (buffer) {
    const bytes = new Uint8Array(buffer)

    if (bytes.length === 0 || bytes.length % 3 !== 0) {
      console.error('Invalid mood file (${bytes.length} bytes is not a multiple of 3)')
      return
    }

    const pixels = bytes.length / 3

    const canvas = document.createElement('canvas')
    canvas.width = pixels
    canvas.height = 1
    canvas.title = name

    const ctx = canvas.getContext('2d')
    const img = ctx.createImageData(pixels, 1)
    const data = img.data

    for (let i = 0; i < pixels; i++) {
      data[i * 4] = bytes[i * 3]     // R
      data[i * 4 + 1] = bytes[i * 3 + 1] // G
      data[i * 4 + 2] = bytes[i * 3 + 2] // B
      data[i * 4 + 3] = 255              // A
    }

    ctx.putImageData(img, 0, 0)
  }
}
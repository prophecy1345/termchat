package app.termchat;

import android.os.SharedMemory;

interface IDecoderService {
    int[] decodeShared(in SharedMemory input, long maxPixels, in SharedMemory output);
}

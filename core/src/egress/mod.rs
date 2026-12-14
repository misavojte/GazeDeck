//! What leaves the process over the network: the gaze broadcaster (one `gazedeck-gaze/1` frame per sample) and the preview socket (grayscale frames to the client). Consumer echoes, pongs and notes go into the current recording. Pairs with the `host_ingress` stamp.


pub mod broadcaster;
pub mod preview_ws;

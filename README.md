# CCTV PPV

Ứng dụng desktop Windows viết bằng Rust để xem camera IP trên mạng nội bộ.

## Chạy

```powershell
cargo run --release
```

Tải `CCTV-PPV-Setup.exe` trong Releases và chạy bộ cài. Bộ cài chứa FFmpeg nên không cần cài thêm hay chỉnh `PATH`. Khi chạy từ mã nguồn, đặt `ffmpeg.exe` cạnh file ứng dụng hoặc trong `PATH`. Camera phải cung cấp URL RTSP/HTTP; quét ONVIF tìm thiết bị, sau đó nhập URL luồng và tài khoản nếu cần vào URL. Dùng tài khoản chỉ có quyền xem. Dữ liệu camera lưu ở `%APPDATA%\cctv-ppv\config.json`; URL có thông tin đăng nhập được lưu dạng văn bản thuần trên máy, vì vậy hãy bảo vệ tài khoản Windows.

Ứng dụng quét ONVIF WS-Discovery trong mạng LAN. Một số thiết bị hoặc firewall không hỗ trợ multicast; khi đó thêm camera thủ công. Xem lại sử dụng các bản ghi do ứng dụng tạo trong thư mục Videos/CCTV-PPV. Ứng dụng không truy xuất lịch sử lưu trên NVR.

## Tạo release

Workflow chạy thủ công trong Actions để tải bộ cài `.exe`, hoặc push tag `v*` để tạo GitHub Release. Workflow tải FFmpeg bản LGPL từ [FFmpeg-Builds](https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases), đóng gói `ffmpeg.exe` và giấy phép đi kèm. Mã nguồn FFmpeg có tại [FFmpeg](https://ffmpeg.org/download.html).

```powershell
git tag v0.1.2
git push origin v0.1.2
```

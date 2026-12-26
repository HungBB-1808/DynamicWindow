# DynamicWindows

Đảo động cho Windows 11, viết bằng Rust, vẽ trực tiếp bằng GPU.

## Chạy

    cargo run --release

- Rê chuột: đảo phồng nhẹ. Bấm: mở rộng. Rời chuột 0,65 giây hoặc bấm lần nữa: thu lại.
- Lăn chuột trên đảo: chỉnh âm lượng.
- Bấm chuột phải vào đảo hoặc biểu tượng ở khay hệ thống: mở cài đặt, thoát.
- Mở chương trình lần nữa khi nó đang chạy: hiện cửa sổ cài đặt.

## Cài đặt

Kiểu kính, kích thước, vị trí, khoảng cách tới mép trên, màn hình hiển thị, bật tắt từng tính năng và tự chạy cùng Windows. Thay đổi có hiệu lực ngay.

Cài đặt và nhật ký lỗi nằm ở `%APPDATA%\DynamicWindows`. Nhật ký (`log.txt`) chỉ ghi sự cố, phiên bản Windows, tên card đồ hoạ và cỡ hiển thị; không ghi tên bài hát hay việc bạn đang làm. Chương trình không gửi gì qua mạng.

## Tính năng

- **Giờ, ngày, pin.**
- **Nhạc**: tên bài, ảnh bìa, lùi/phát/tới, từ mọi ứng dụng có hiện trong bảng media của Windows.
- **Âm lượng và độ sáng**: thanh trượt khi mở, và hiện mức tạm thời khi bạn đổi bằng bàn phím. Độ sáng chỉ có với màn hình laptop.
- **Hẹn giờ**: 5, 15, 25, 45 phút, thêm phút, tạm dừng, có chuông báo.
- **Tự ẩn** khi có ứng dụng toàn màn hình.

## Hai loại kính

- **Kính mờ**: Windows làm mờ nền. Dùng khi thu gọn, khi chạy pin, hoặc khi không chụp được màn hình.
- **Kính lỏng**: chụp phần màn hình phía sau rồi bẻ cong bằng shader. Dùng khi mở rộng. Trong lúc đó đảo không hiện trong ảnh chụp và video quay màn hình.

Tắt "Transparency effects" hoặc "Animation effects" trong Cài đặt Windows thì đảo làm theo.

## Mã nguồn

| File | Việc |
|---|---|
| `src/main.rs` | Cửa sổ, chuột, trạng thái, vòng lặp |
| `src/ui.rs` | Bố cục, nút bấm, nội dung |
| `src/gpu.rs` | Thiết bị đồ hoạ, vẽ khung, bút vẽ |
| `src/media.rs` | Bài hát đang phát |
| `src/system.rs` | Âm lượng, độ sáng, phát hiện toàn màn hình |
| `src/timer.rs` | Hẹn giờ |
| `src/settings.rs` | Cửa sổ cài đặt |
| `src/config.rs` | Đọc, lưu cài đặt; tự chạy cùng Windows |
| `src/tray.rs` | Biểu tượng ở khay hệ thống |
| `src/log.rs` | Nhật ký lỗi |
| `src/capture.rs` | Chụp nền cho kính lỏng |
| `src/spring.rs` | Vật lý lò xo |
| `shaders/glass.hlsl` | Khúc xạ, viền sáng, bóng đổ (biên dịch lúc build) |

`--debug <thư mục>` chạy một bản thử riêng: cài đặt, nhật ký và nhịp khung hình (`frames.txt`) nằm trong thư mục đó.

`assets/icon.ps1` vẽ lại biểu tượng.

## Giấy phép

[MIT](LICENSE)

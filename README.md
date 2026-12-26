# DynamicWindows

Đảo động cho Windows 11, viết bằng Rust, vẽ trực tiếp bằng GPU.

## Chạy

    cargo run --release

- Rê chuột: đảo phồng nhẹ. Bấm: mở rộng. Rời chuột 0,65 giây hoặc bấm lần nữa: thu lại.
- Lăn chuột trên đảo: chỉnh âm lượng.
- Bấm chuột phải: chọn loại kính, thoát.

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
| `src/capture.rs` | Chụp nền cho kính lỏng |
| `src/spring.rs` | Vật lý lò xo |
| `shaders/glass.hlsl` | Khúc xạ, viền sáng, bóng đổ (biên dịch lúc build) |

`--debug <thư mục>` ghi nhịp khung hình vào `frames.txt`.

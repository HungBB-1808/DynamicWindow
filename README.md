# DynamicWindows

Đảo động cho Windows 11, viết bằng Rust, vẽ trực tiếp bằng GPU.

## Chạy

    cargo run --release

- Rê chuột: đảo phồng nhẹ. Bấm: mở rộng. Rời chuột 0,65 giây hoặc bấm lần nữa: thu lại.
- Lăn chuột trên đảo: chỉnh âm lượng.
- Kéo đảo lên: thu thành giọt nước ở mép màn hình, chỉ hiện giờ hoặc nút nhạc. Kéo xuống: trở lại như cũ.
- Bấm chuột phải vào đảo hoặc biểu tượng ở khay hệ thống: mở cài đặt, thoát.
- Mở chương trình lần nữa khi nó đang chạy: hiện cửa sổ cài đặt.

## Cài đặt

Thanh ứng dụng, kiểu kính, kích thước, vị trí, khoảng cách tới mép trên, màn hình hiển thị, bật tắt từng tính năng và tự chạy cùng Windows. Thay đổi có hiệu lực ngay.

Cài đặt và nhật ký lỗi nằm ở `%APPDATA%\DynamicWindows`. Nhật ký (`log.txt`) chỉ ghi sự cố, phiên bản Windows, tên card đồ hoạ và cỡ hiển thị; không ghi tên bài hát hay việc bạn đang làm. Chương trình không gửi gì qua mạng; riêng ô tìm ứng dụng, khi không có kết quả và bạn nhấn Enter, sẽ mở trình duyệt để tìm trên Google.

## Tính năng

- **Giờ, ngày, pin.**
- **Nhạc**: tên bài, ảnh bìa, lùi/phát/tới, từ mọi ứng dụng có hiện trong bảng media của Windows.
- **Âm lượng và độ sáng**: thanh trượt khi mở, và hiện mức tạm thời khi bạn đổi bằng bàn phím. Độ sáng chỉ có với màn hình laptop.
- **Hẹn giờ**: 5, 15, 25, 45 phút, thêm phút, tạm dừng, có chuông báo.
- **Tự ẩn** khi có ứng dụng toàn màn hình.

## Thanh ứng dụng

Mặc định tắt. Bật trong cài đặt, chọn **Luôn hiện** hoặc **Tự ẩn** (chạm mép dưới màn hình để hiện). Khi bật, taskbar của Windows được cất đi.

- Lấy sẵn các ứng dụng đã ghim trên taskbar, đúng thứ tự. Kéo để đổi chỗ, bấm chuột phải để ghim, bỏ ghim, chọn cửa sổ.
- Bấm để mở, chuyển tới hoặc thu nhỏ. Bấm chuột giữa để mở thêm cửa sổ.
- Kính lúp: tìm ứng dụng, không cần gõ dấu, hiểu chữ cái đầu (`vsc`) và tên tiếng Việt của ứng dụng có sẵn.
- Hai nút bên phải mở bảng Wi-Fi, âm thanh, pin và bảng thông báo của Windows.
- Bấm chuột phải vào chỗ trống: tạm hiện taskbar Windows, ví dụ để dùng biểu tượng ở khay hệ thống.

Taskbar được trả lại khi thoát hoặc tắt thanh. Một tiến trình canh gác nhỏ trả lại taskbar nếu chương trình bị tắt ngang.

## Kéo thả và khay giữ tạm

Kéo file, ảnh trên trang web hoặc đoạn chữ vào đảo. Hàng biểu tượng trượt theo chuột, thả vào nơi muốn đưa tới:

- **Giữ trên đảo:** để tạm trên khay. Mở đảo rồi kéo từng mục hoặc cả khay sang chỗ khác; bấm vào một mục để gửi, mở, lưu hoặc bỏ ra.
- **Messenger, Zalo:** hiện những người và nhóm nhắn gần đây, bấm vào ai là gửi ngay cho người đó.
- **Gmail:** mở sẵn thư mới, nội dung đã chép, bạn nhấn Ctrl+V để đính kèm.
- **Lưu về máy:** ảnh vào thư mục Ảnh, thứ khác vào Tải xuống. **Sao chép:** đưa vào clipboard.

Messenger cần một thẻ `facebook.com/messages` đang mở trong Edge, Chrome, Brave, Cốc Cốc, Vivaldi hoặc Opera. Zalo cần bản cài trên máy đang mở (thu nhỏ cũng được, ẩn xuống khay thì không).

Đảo đọc danh sách trò chuyện đang hiện để lấy tên, không lưu lại và không gửi đi đâu. Nó chỉ nhấn gửi khi cửa sổ, người nhận ở đầu khung chat và ô đang gõ đều khớp với người đã chọn. Nếu không chắc, hoặc ô chat đang có tin viết dở, nó dừng lại và giữ nội dung trên khay. Zalo không cho biết mã của từng người, nên các cuộc trò chuyện trùng tên không chọn được. Việc gửi chạy ngầm khoảng 2–3 giây: cửa sổ được làm trong suốt trong lúc đó rồi trả về đúng chỗ cũ, nên bạn không thấy nó mở ra. Trong lúc ấy nó vẫn giữ bàn phím; nếu bạn gõ phím, đảo dừng lại và không gửi. Đảo chỉ đếm là có phím được gõ, không xem là phím gì. Nội dung gửi có đi qua clipboard. Mở khung chat có thể làm người kia thấy "Đã xem".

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
| `src/dock.rs` | Thanh ứng dụng |
| `src/launcher.rs` | Ô tìm ứng dụng |
| `src/apps.rs` | Cửa sổ đang mở, ứng dụng đã cài, biểu tượng (tiến trình phụ `--shell`) |
| `src/share.rs` | Kéo thả: chọn nơi gửi, người nhận |
| `src/shelf.rs` | Nhận và trả nội dung kéo thả, khay giữ tạm, clipboard |
| `src/strip.rs` | Hàng biểu tượng trượt theo chuột |
| `src/chat.rs` | Gửi qua Messenger, Zalo đang mở (tiến trình phụ `--chat`) |
| `src/helper.rs` | Tiến trình phụ dùng chung |
| `src/taskbar.rs` | Cất và trả taskbar của Windows (tiến trình canh gác `--guard`) |
| `src/capture.rs` | Chụp nền cho kính lỏng |
| `src/spring.rs` | Vật lý lò xo |
| `shaders/glass.hlsl` | Khúc xạ, viền sáng, bóng đổ (biên dịch lúc build) |

`--debug <thư mục>` chạy một bản thử riêng: cài đặt, nhật ký và nhịp khung hình (`frames.txt`) nằm trong thư mục đó.

Bản thử không đụng tới taskbar thật, trừ khi đặt biến môi trường `DW_TASKBAR`.

`assets/icon.ps1` vẽ lại biểu tượng.

## Giấy phép

[MIT](LICENSE)

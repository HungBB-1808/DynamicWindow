<img src="assets/logo.png" width="96" alt="Logo DynamicWindows">

# DynamicWindows

**Tiếng Việt** · [English](README.en.md)

Đảo động cho Windows 11, viết bằng Rust, vẽ trực tiếp bằng GPU.

*A liquid glass Dynamic Island and dock for Windows 11, written in Rust. The interface is available in English and Vietnamese.*

## Cài đặt

Tải `DynamicWindows-Setup.exe` ở [trang phát hành](https://github.com/HungBB-1808/DynamicWindow/releases/latest) rồi mở nó. Chương trình được cài vào `%LOCALAPPDATA%\Programs\DynamicWindows`, chỉ cho tài khoản của bạn nên không cần quyền quản trị. Cập nhật thì mở file cài mới. Gỡ trong phần **Ứng dụng đã cài đặt** của Windows; lúc gỡ có ô chọn xoá luôn cài đặt và nhật ký.

File cài chưa được ký số nên Windows SmartScreen có thể cảnh báo, và Smart App Control nếu đang bật sẽ chặn. `SHA256SUMS.txt` đi kèm để đối chiếu file tải về. Xem [chính sách ký số](CODE_SIGNING.md).

Cần Windows 11, hoặc Windows 10 bản 2004 trở lên (chưa thử kỹ trên Windows 10).

Tự build: `cargo run --release`, cần Rust bản `x86_64-pc-windows-gnu` và MinGW-w64.

## Sử dụng

- Rê chuột: đảo phồng nhẹ. Bấm: mở rộng. Rời chuột 0,65 giây hoặc bấm lần nữa: thu lại.
- Lăn chuột trên đảo: chỉnh âm lượng.
- Kéo đảo lên: thu thành giọt nước ở mép màn hình, chỉ hiện giờ hoặc nút nhạc. Kéo xuống: trở lại như cũ.
- Bấm chuột phải vào đảo hoặc biểu tượng ở khay hệ thống: mở cài đặt, thoát.
- Mở chương trình lần nữa khi nó đang chạy: hiện cửa sổ cài đặt.

## Tuỳ chỉnh

Ngôn ngữ (Tiếng Việt, English), thanh ứng dụng, kiểu kính, kích thước, vị trí, khoảng cách tới mép trên, màn hình hiển thị, bật tắt từng tính năng và tự chạy cùng Windows. Thay đổi có hiệu lực ngay.

Cài đặt và nhật ký lỗi nằm ở `%APPDATA%\DynamicWindows`. Nhật ký (`log.txt`) chỉ ghi sự cố, phiên bản Windows, tên card đồ hoạ, cỡ hiển thị và mã của ứng dụng có thông báo được hiện hay bỏ qua; không ghi nội dung tin, tên người hay tên bài hát.

Chương trình không tự gửi gì của bạn qua mạng. Ngoài những thứ bạn chọn gửi, nó chỉ ra mạng trong ba việc:

- mỗi ngày một lần hỏi GitHub số của bản mới nhất, và báo trên đảo nếu có; nó không tự tải hay tự cài. Tắt được ở mục **Báo khi có bản mới**.
- ô tìm ứng dụng, khi không có kết quả và bạn nhấn Enter, mở trình duyệt để tìm trên Google;
- khi có tin Messenger mà trình duyệt chưa được phép báo, mở trang tin nhắn của chính bạn trong một cửa sổ ẩn để đọc. Tắt được ở mục **Tự đọc nội dung tin Messenger**.

Chi tiết ở [chính sách riêng tư](PRIVACY.md).

## Tính năng

- **Giờ, ngày, pin.**
- **Nhạc**: tên bài, ảnh bìa, lùi/phát/tới, từ mọi ứng dụng có hiện trong bảng media của Windows.
- **Âm lượng và độ sáng**: thanh trượt khi mở, và hiện mức tạm thời khi bạn đổi bằng bàn phím. Độ sáng chỉ có với màn hình laptop.
- **Hẹn giờ**: 5, 15, 25, 45 phút, thêm phút, tạm dừng, có chuông báo.
- **Tự ẩn** khi có ứng dụng toàn màn hình.

## Thanh ứng dụng

Bật sẵn, thay cho taskbar của Windows. Trong cài đặt có thể chọn **Luôn hiện**, **Tự ẩn** (chạm mép dưới màn hình để hiện) hoặc **Tắt** để dùng lại taskbar.

- Lấy sẵn các ứng dụng đã ghim trên taskbar, đúng thứ tự. Kéo để đổi chỗ, bấm chuột phải để ghim, bỏ ghim, chọn cửa sổ.
- Bấm để mở, chuyển tới hoặc thu nhỏ. Bấm chuột giữa để mở thêm cửa sổ.
- **Xem trước cửa sổ:** rê chuột vào biểu tượng đang mở thì thấy hình sống của từng cửa sổ. Bấm vào hình để chuyển tới, bấm dấu X hoặc bấm chuột giữa để đóng. Hình do Windows chiếu thẳng ra, chương trình không chụp hay lưu lại gì.
- **Thả file lên biểu tượng** để mở bằng ứng dụng đó. Thả lên File Explorer thì mở thư mục hoặc chỉ ra chỗ của file, thả lên Zalo thì đảo hỏi muốn gửi cho ai. Cầm file dừng gần một giây trên biểu tượng đang mở thì cửa sổ của nó hiện lên để thả thẳng vào trong.
- **Phím Windows** mở bảng ứng dụng bằng kính thay cho menu Start, bấm lần nữa để đóng. Các tổ hợp như Windows + E, Windows + L vẫn như cũ, **Ctrl + Esc** vẫn mở menu Start gốc, và tắt được trong cài đặt. Khi có ứng dụng toàn màn hình, hoặc cửa sổ đang dùng chạy quyền quản trị, thì phím này vẫn mở menu Start của Windows.
- **Nút nguồn** ở góc bảng ứng dụng: khoá, ngủ, đăng xuất, khởi động lại, tắt máy. Dùng được bằng phím: Windows, Tab, mũi tên, Enter. Bấm chuột phải vào chỗ trống trên thanh cũng có. Ứng dụng còn việc chưa lưu thì Windows dừng lại hỏi, không bị ép đóng.
- Kính lúp mở cùng bảng đó: tìm ứng dụng, không cần gõ dấu, hiểu chữ cái đầu (`vsc`) và tên tiếng Việt của ứng dụng có sẵn.
- Nút mạng, Bluetooth, âm lượng ở bên phải mở **bảng điều khiển nhanh**: bật tắt Wi-Fi và Bluetooth, chỉnh âm lượng và độ sáng, chiếu hình, chụp hình, gọi lại taskbar gốc trong 20 giây. Bấm mũi tên cạnh Wi-Fi hoặc Bluetooth để mở danh sách ngay trong bảng:
  - **Wi-Fi:** xem mạng quanh đây, nối mạng đã lưu, gõ mật khẩu mạng mới, ngắt. Từ Windows 11 24H2, Windows chỉ cho xem các mạng khi quyền Vị trí đang bật; chưa có quyền thì bảng có nút dẫn tới đúng chỗ. Mạng công ty cần tài khoản thì mở phần cài đặt của Windows.
  - **Bluetooth:** tìm và ghép thiết bị mới, nối hoặc ngắt tai nghe và loa. Chuột, bàn phím, điện thoại tự nối khi được bật lên, Windows không cho ứng dụng ra lệnh nối.
- **Ngôn ngữ gõ** (VI, EN...): bấm để chọn trong các ngôn ngữ và bàn phím đã cài trên máy. Nút chỉ hiện khi máy có từ hai kiểu gõ trở lên.
- **Windows + phím cách** đi lần lượt qua mọi ngôn ngữ theo thứ tự cố định, giữ thêm Shift thì đi ngược. Windows vốn chỉ qua lại giữa hai thứ dùng gần nhất, nên khi máy có từ ba kiểu gõ, chương trình đón tổ hợp này trước Windows. Nó chỉ xét phím cách lúc phím Windows đang được giữ, không ghi lại phím nào, và tắt được trong cài đặt. Khi cửa sổ đang dùng chạy quyền quản trị thì vẫn là cách của Windows.
- **Mũi tên lên**: các phần mềm đang chạy ngầm như UniKey, giống khay biểu tượng ẩn của Windows. Bảng chỉ có biểu tượng, rê chuột vào mới hiện tên. Biểu tượng đổi theo phần mềm (V hoặc E). Bấm, bấm đúp, bấm chuột phải đều được chuyển tới đúng phần mềm đó.
- Nút chuông mở **bảng thông báo** riêng: các thông báo đang có, bấm để mở, xoá từng cái hoặc xoá hết, kèm lịch tháng. Chấm đỏ là có thông báo chưa xem.
- Chiếu hình, chụp hình và Cài đặt vẫn mở phần có sẵn của Windows.
- **Bấm chuột phải vào ứng dụng**, trên thanh hoặc trong bảng ứng dụng, có đủ lựa chọn như Windows: mục riêng của ứng dụng (cửa sổ ẩn danh của Edge, ISE của PowerShell...), file mở gần đây, **chạy bằng quyền quản trị**, mở vị trí file, thuộc tính, gỡ cài đặt, ghim, đóng. Ứng dụng bị treo thì có thêm mục buộc dừng; giữ Shift lúc bấm thì mục này luôn hiện. Ctrl + Shift + bấm cũng chạy bằng quyền quản trị.
- **Bấm chuột phải vào nút tìm kiếm:** Quản lý tác vụ, Cài đặt Windows, Terminal, Quản lý thiết bị... như khi bấm chuột phải vào nút Start. Bấm vào chỗ trống thì có mục tắt máy và tạm hiện taskbar Windows.
- **Cửa sổ chảy ra từ biểu tượng** khi mở ứng dụng và chảy ngược về đó khi thu nhỏ, uốn thành phễu như trên macOS. Bấm giữa chừng thì nó quay ngược lại từ chỗ đang đứng. Alt+Tab chỉ là chuyển cửa sổ nên hiện ngay, không hiệu ứng. Tắt được trong cài đặt. Hiệu ứng dùng vài hàm của Windows không có trong tài liệu; bản Windows nào không có thì trở về hiệu ứng mặc định. Cửa sổ luôn nằm trên cùng thì hiện như thường.

Taskbar được trả lại khi thoát hoặc tắt thanh. Một tiến trình canh gác nhỏ trả lại taskbar nếu chương trình bị tắt ngang.

## Kéo thả và khay giữ tạm

Kéo file, ảnh trên trang web hoặc đoạn chữ vào đảo. Hàng biểu tượng trượt theo chuột, thả vào nơi muốn đưa tới:

- **Giữ trên đảo:** để tạm trên khay. Mở đảo rồi kéo từng mục hoặc cả khay sang chỗ khác; bấm vào một mục để gửi, mở, lưu hoặc bỏ ra.
- **Messenger, Zalo:** hiện những người và nhóm nhắn gần đây, bấm vào ai là gửi ngay cho người đó.
- **Gmail:** mở sẵn thư mới, nội dung đã chép, bạn nhấn Ctrl+V để đính kèm.
- **Lưu về máy:** ảnh vào thư mục Ảnh, file khác vào Tải xuống. Đổi được từng nơi ở mục **Lưu ảnh vào** và **Lưu file vào** trong cài đặt. Trùng tên thì lưu thành bản mới, không ghi đè. Chưa lưu được cả một thư mục. **Sao chép:** đưa vào clipboard.

Messenger chỉ cần một trình duyệt đang mở và đã đăng nhập Facebook: Edge, Chrome, Brave, Cốc Cốc, Vivaldi hoặc Opera. Zalo cần bản cài trên máy đang mở (thu nhỏ cũng được, ẩn xuống khay thì không). Khi không có trang tin nhắn nào dùng được mà không đụng tới thứ bạn đang nhìn, đảo mở một cửa sổ Messenger riêng bằng chính trình duyệt đó: cửa sổ vô hình, không có trên taskbar, và tự đóng sau khi tải lên xong. Loại tệp nào Messenger không nhận (như `.zip`) thì đảo báo lại đúng lời của trang.

Đảo đọc danh sách trò chuyện đang hiện để lấy tên, không lưu lại và không gửi đi đâu. Nó chỉ nhấn gửi khi cửa sổ, người nhận ở đầu khung chat và ô đang gõ đều khớp với người đã chọn. Nếu không chắc, hoặc ô chat đang có tin viết dở, nó dừng lại và giữ nội dung trên khay. Zalo không cho biết mã của từng người, nên các cuộc trò chuyện trùng tên không chọn được. Việc gửi chạy ngầm khoảng 2–3 giây: cửa sổ được làm trong suốt trong lúc đó rồi trả về đúng chỗ cũ, nên bạn không thấy nó mở ra. Trong lúc ấy nó vẫn giữ bàn phím; nếu bạn gõ phím, đảo dừng lại và không gửi. Đảo chỉ đếm là có phím được gõ, không xem là phím gì. Nội dung gửi có đi qua clipboard. Mở khung chat có thể làm người kia thấy "Đã xem".

## Tin nhắn đến

Tin mới bung ra thành thẻ khoảng 3 giây rồi thu lại, sau đó còn số tin chưa đọc. Rê chuột vào thẻ là có ô trả lời, Enter để gửi. Bấm vào thẻ để mở đúng cuộc trò chuyện. Tin của cùng một người được gom vào một mục; bấm mũi tên hướng xuống để xổ ra tối đa 5 tin gần nhất. Bấm đảo rồi bấm số tin để xem lại 5 người nhắn gần nhất (Esc để thôi trả lời).

- Ứng dụng nhắn tin phải đang mở. Đảo lấy tin theo bốn đường, đường nào có trước thì dùng, không báo trùng:
  - thông báo của Windows, vốn được bật sẵn;
  - cửa sổ báo tin do Zalo hoặc trình duyệt tự vẽ ở góc màn hình;
  - trang Messenger đang hiện mà bạn đang dùng cửa sổ khác: đảo đọc các dòng chưa đọc trong danh sách trò chuyện;
  - tiêu đề thẻ của Facebook hoặc Messenger, kể cả khi bạn đang xem trang chủ Facebook: chỉ biết ai nhắn, có khi chỉ biết là có thêm, nên đảo đọc thêm nội dung như nói ở dưới.
- Không phải cài đặt gì để đọc được tin Messenger: trang chưa được phép gửi thông báo thì đảo tự đọc nội dung và ảnh trong một cửa sổ vô hình của chính trình duyệt đó, không mở cuộc trò chuyện nào, rồi đóng lại. Việc này mất khoảng 3 giây, chờ lúc bạn ngơi tay, và tắt được trong Cài đặt. Nếu bạn cho phép `facebook.com` gửi thông báo trong trình duyệt thì tin tới nhanh hơn, và không sót khi một người nhắn liên tiếp.
- Ứng dụng khác (Telegram, WhatsApp, Teams, Discord, X, Slack, Viber, LINE...) được nhận qua thông báo của Windows. Ứng dụng lạ cũng được nhận nếu thông báo của nó có ô trả lời. Trả lời ngay trên đảo được khi chính ứng dụng đặt ô trả lời trong thông báo và cho gọi lại; không thì bấm vào để mở ứng dụng.
- WhatsApp, Discord, Instagram, Teams, Telegram và trang tin nhắn của X mở ở thẻ khuất: đảo báo số tin chưa đọc theo tiêu đề thẻ.
- Trình duyệt đang thu nhỏ mà Facebook lại ở thẻ khuất thì chỉ còn đường thông báo.
- Ảnh đại diện được chụp từ chính cửa sổ đang hiện người đó, hoặc lấy từ thông báo; không tải gì từ mạng. Không có ảnh thì đảo hiện chữ cái đầu của tên.
- Nội dung tin và ảnh đại diện chỉ nằm trong bộ nhớ, không ghi ra đĩa hay nhật ký. Tắt được trong cài đặt.
- Windows không báo cho ứng dụng thường khi có tin mới, nên đảo hỏi mỗi giây (khoảng 1 ms CPU mỗi lần). Để biết trang web nào gửi thông báo, đảo đọc đúng dòng của thông báo đó trong kho thông báo của Windows trên máy; kho này không có tài liệu chính thức nên có thể ngừng hoạt động sau một bản cập nhật.

## Hai loại kính

- **Kính mờ**: Windows làm mờ nền. Dùng khi đảo thu gọn, khi chạy pin, hoặc khi không chụp được màn hình.
- **Kính lỏng**: chụp phần màn hình phía sau rồi bẻ cong bằng shader. Dùng cho đảo khi mở rộng, thanh ứng dụng, bảng điều khiển nhanh, bảng thông báo, ô tìm ứng dụng và menu chuột phải. Trong lúc kính đang chuyển động theo nền, phần đó không hiện trong ảnh chụp và video quay màn hình. Thanh ứng dụng chỉ chụp liên tục khi có cửa sổ nằm phía sau hoặc bạn đang dùng tới, còn lại giữ một ảnh nền tĩnh.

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
| `src/launcher.rs` | Bảng ứng dụng: ô tìm, các ứng dụng, nút nguồn |
| `src/power.rs` | Khoá, ngủ, đăng xuất, khởi động lại, tắt máy |
| `src/apps.rs` | Cửa sổ đang mở, ứng dụng đã cài, biểu tượng (tiến trình phụ `--shell`) |
| `src/share.rs` | Kéo thả: chọn nơi gửi, người nhận |
| `src/shelf.rs` | Nhận và trả nội dung kéo thả, khay giữ tạm, clipboard |
| `src/strip.rs` | Hàng biểu tượng trượt theo chuột |
| `src/mail.rs`, `src/origin.rs`, `src/popup.rs`, `src/reply.rs` | Tin nhắn đến, trang web đã gửi, cửa sổ báo tin tự vẽ, và ô gõ trả lời |
| `src/logo.rs`, `src/face.rs` | Logo ứng dụng, ảnh đại diện |
| `src/chat.rs` | Gửi qua Messenger, Zalo đang mở (tiến trình phụ `--chat`) |
| `src/answer.rs` | Trả lời hoặc mở tin qua chính thông báo của ứng dụng |
| `src/quick.rs` | Bảng điều khiển nhanh, trang Wi-Fi, Bluetooth, thông báo và lịch |
| `src/wifi.rs`, `src/blue.rs`, `src/notes.rs` | Mạng Wi-Fi, thiết bị Bluetooth, thông báo của Windows |
| `src/lang.rs` | Ngôn ngữ và bàn phím đang dùng, đã cài |
| `src/keys.rs` | Đón phím Windows, và Windows + phím cách |
| `src/icons.rs` | Khay phần mềm chạy ngầm: nhận biểu tượng rồi chuyển tiếp cho Windows |
| `src/preview.rs` | Bảng xem trước cửa sổ khi rê chuột vào biểu tượng |
| `src/bloom.rs` | Cửa sổ chảy ra và về biểu tượng |
| `src/menu.rs` | Menu chuột phải |
| `src/own.rs` | Cửa sổ Messenger riêng, vô hình |
| `src/words.rs` | Tiếng Việt và tiếng Anh |
| `src/setup.rs` | Cài và gỡ (`--install`, `--uninstall`, thêm `--quiet` để không hỏi) |
| `src/update.rs` | Hỏi GitHub xem có bản mới (tiến trình phụ `--update`) |
| `src/helper.rs` | Tiến trình phụ dùng chung |
| `src/taskbar.rs` | Cất và trả taskbar của Windows (tiến trình canh gác `--guard`) |
| `src/capture.rs`, `src/glass.rs` | Chụp nền cho kính lỏng, dùng chung cho mọi mặt kính |
| `src/spring.rs` | Vật lý lò xo |
| `shaders/glass.hlsl` | Khúc xạ, viền sáng, bóng đổ (biên dịch lúc build) |

`--debug <thư mục>` chạy một bản thử riêng: cài đặt, nhật ký và nhịp khung hình (`frames.txt`) nằm trong thư mục đó.

Bản thử không đụng tới taskbar thật, trừ khi đặt biến môi trường `DW_TASKBAR`. `DW_TRAY=1` bật khay phần mềm chạy ngầm và `DW_BLOOM=1` bật hiệu ứng mở cửa sổ, `DW_KEYS=1` cho đón phím Windows và Windows + phím cách, `DW_POWER=1` cho nút nguồn làm thật (không có thì chỉ ghi nhật ký), `DW_ICON=1` cho báo Windows đọc lại biểu tượng sau khi file chạy đổi. `DW_UPDATE=<cổng>/<đường dẫn>` hỏi bản mới từ một máy chủ giả trên máy này. `DW_SETUP=<thư mục>` cài thử vào thư mục đó.

`.github/workflows/build.yml` build và chạy kiểm thử mỗi lần đẩy mã. Đẩy nhãn `v` cộng với số bản trong `Cargo.toml` (ví dụ `v0.1.1`) thì nó tạo thêm một bản phát hành nháp, chờ bấm Publish.

`assets/icon.ps1` dựng `icon.ico` từ `logo.png`.

## Chính sách ký số (Code signing policy)

Xem [CODE_SIGNING.md](CODE_SIGNING.md).

## Giấy phép

[MIT](LICENSE). Giấy phép của các thư viện đi kèm nằm trong [THIRD-PARTY.txt](THIRD-PARTY.txt).

Tên và logo Messenger, Facebook, Gmail, Zalo thuộc về chủ sở hữu của chúng, chỉ dùng để chỉ đúng ứng dụng đó. Dự án này không liên kết với các công ty ấy. Nét vẽ logo Messenger và Facebook lấy từ [Simple Icons](https://github.com/simple-icons/simple-icons).

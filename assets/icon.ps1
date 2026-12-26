# Vẽ lại icon.ico. Chỉ cần chạy khi muốn đổi biểu tượng.
Add-Type -AssemblyName System.Drawing
function Round($x,$y,$w,$h,$r){ $p=New-Object Drawing.Drawing2D.GraphicsPath; $d=2*$r; $p.AddArc($x,$y,$d,$d,180,90); $p.AddArc($x+$w-$d,$y,$d,$d,270,90); $p.AddArc($x+$w-$d,$y+$h-$d,$d,$d,0,90); $p.AddArc($x,$y+$h-$d,$d,$d,90,90); $p.CloseFigure(); $p }
$images=foreach($n in 16,20,24,32,40,48,64,256){
  $b=New-Object Drawing.Bitmap $n,$n; $g=[Drawing.Graphics]::FromImage($b); $g.SmoothingMode='AntiAlias'; $g.PixelOffsetMode='HighQuality'
  $s=$n/64.0
  $box=Round (2*$s) (2*$s) (60*$s) (60*$s) (15*$s)
  $r=New-Object Drawing.RectangleF 0,0,$n,$n
  $g.FillPath((New-Object Drawing.Drawing2D.LinearGradientBrush $r,([Drawing.Color]::FromArgb(255,236,72,153)),([Drawing.Color]::FromArgb(255,59,91,219)),50),$box)
  # Viên thuốc; ở cỡ nhỏ thì to hơn một chút để vẫn nhìn ra
  $k=if($n -le 24){1.12}else{1.0}; $w=42*$s*$k; $h=17*$s*$k; $x=($n-$w)/2; $y=if($n -le 24){($n-$h)/2}else{17*$s}
  $pill=Round $x $y $w $h ($h/2-0.01)
  $g.FillPath((New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(235,14,16,24))),$pill)
  if($n -ge 32){ $g.DrawPath((New-Object Drawing.Pen ([Drawing.Color]::FromArgb(150,255,255,255)),([math]::Max(1,1.2*$s))),$pill) }
  $c=5.5*$s*$k; $g.FillEllipse([Drawing.Brushes]::White,$x+$w-$h/2-$c/2-1*$s,$y+$h/2-$c/2,$c,$c)
  $m=New-Object IO.MemoryStream; $b.Save($m,[Drawing.Imaging.ImageFormat]::Png); if($n -eq 256){$b.Save("$PSScriptRoot\icon.png",[Drawing.Imaging.ImageFormat]::Png)}; $g.Dispose(); $b.Dispose()
  [pscustomobject]@{N=$n;Data=$m.ToArray()}
}
$o=New-Object IO.MemoryStream; $w=New-Object IO.BinaryWriter $o; $w.Write([int16]0);$w.Write([int16]1);$w.Write([int16]$images.Count); $at=6+16*$images.Count
foreach($i in $images){ $e=[byte]($i.N % 256); $w.Write($e);$w.Write($e);$w.Write([int16]0);$w.Write([int16]1);$w.Write([int16]32);$w.Write([int]$i.Data.Length);$w.Write([int]$at);$at+=$i.Data.Length }
foreach($i in $images){ $w.Write([byte[]]$i.Data) }
[IO.File]::WriteAllBytes("$PSScriptRoot\icon.ico",$o.ToArray())

# Dựng icon.ico từ logo.png. Chỉ cần chạy khi đổi logo.
Add-Type -AssemblyName System.Drawing
$logo=[Drawing.Image]::FromFile("$PSScriptRoot\logo.png")
$images=foreach($n in 16,20,24,32,40,48,64,256){
  $b=New-Object Drawing.Bitmap $n,$n; $g=[Drawing.Graphics]::FromImage($b); $g.InterpolationMode='HighQualityBicubic'; $g.PixelOffsetMode='HighQuality'
  $a=New-Object Drawing.Imaging.ImageAttributes; $a.SetWrapMode('TileFlipXY')
  $g.DrawImage($logo,(New-Object Drawing.Rectangle 0,0,$n,$n),0,0,$logo.Width,$logo.Height,'Pixel',$a)
  $m=New-Object IO.MemoryStream; $b.Save($m,[Drawing.Imaging.ImageFormat]::Png); $g.Dispose(); $b.Dispose()
  [pscustomobject]@{N=$n;Data=$m.ToArray()}
}
$logo.Dispose()
$o=New-Object IO.MemoryStream; $w=New-Object IO.BinaryWriter $o; $w.Write([int16]0);$w.Write([int16]1);$w.Write([int16]$images.Count); $at=6+16*$images.Count
foreach($i in $images){ $e=[byte]($i.N % 256); $w.Write($e);$w.Write($e);$w.Write([int16]0);$w.Write([int16]1);$w.Write([int16]32);$w.Write([int]$i.Data.Length);$w.Write([int]$at);$at+=$i.Data.Length }
foreach($i in $images){ $w.Write([byte[]]$i.Data) }
[IO.File]::WriteAllBytes("$PSScriptRoot\icon.ico",$o.ToArray())
